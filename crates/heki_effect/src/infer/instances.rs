//! What an `isinstance` test leaves of the classes a value may be.

use super::{Engine, instance_of};
use crate::resolver;
use crate::types::{Excluded, Obj, Opening, Ty};

impl Engine<'_, '_> {
    /// The type of a value of type `t` once `isinstance(value, classes)` is `truth`, `None` when
    /// the test narrows nothing: true keeps the instances of those classes among what it may be,
    /// and meets each other instance with each tested class ([`Self::also_instance_of`]); a value
    /// of no known type is an instance of them, and so is one that may be another object than an
    /// instance it names ([`Obj::open`]); one candidate of the value's class
    /// ([`Opening::Candidate`]) is met as it is, and stays one. When the instances met are more
    /// classes than one type holds, the tested classes stand for them whole where no instance is
    /// one of them, and the test narrows nothing where one is or the tested classes are too many
    /// too. False drops them unless a class has a custom metaclass. A value left with no instance
    /// is of unknown class ([`Narrowed`]). An instance false keeps excludes the tested project
    /// subclasses of its class ([`Obj::excluded`]).
    ///
    /// What true leaves is one candidate where the value may be of a class it does not name
    /// (`ProjectDecls::admits_more`, `ProjectDecls::first_subclasses_of_both`).
    pub(super) fn narrow(
        &self,
        t: Option<&Ty>,
        classes: &[String],
        truth: bool,
    ) -> Option<Option<Ty>> {
        let (project, kb, asker) = (self.cx.project, self.cx.kb, self.cx.asker());
        let is_a = |c: &str| {
            classes
                .iter()
                .any(|k| c == k || project.specializes(c, k, kb))
        };
        let members = t.map_or(&[][..], Ty::members);
        if truth {
            let candidate = |t: Ty, one: bool| t.opened_as(one.then_some(Opening::Candidate));
            let whole = || Ty::of_members(classes.iter().map(|k| instance_of(k)));
            let admits = classes.iter().any(|k| project.admits_more(k, kb, asker));
            if members.is_empty() || members.iter().any(|o| o.open > Some(Opening::Candidate)) {
                return whole().map(|t| Some(candidate(t, admits)));
            }
            let most = Ty::part_limit(members);
            let (mut kept, others): (Vec<Obj>, Vec<Obj>) =
                members.iter().cloned().partition(|o| is_a(&o.class));
            let none_passed = kept.is_empty();
            let mut open: Vec<&String> = Vec::new();
            for o in &others {
                for k in classes {
                    match self.also_instance_of(o, k, most) {
                        Some(both) => kept.extend(both),
                        None => open.push(k),
                    }
                }
            }
            // A tested class heki cannot meet with an instance the value may be counts whole,
            // unless an instance it may be is one of the tested classes.
            if none_passed {
                kept.extend(open.into_iter().map(|k| instance_of(k)));
            }
            if kept.is_empty() {
                return Some(None);
            }
            let names = |c: &String| kept.iter().any(|m| project.always_derives(c, &m.class));
            let left_out = |o: &Obj, k: &String| {
                let class = project.canonical(&o.class);
                let both = project.first_subclasses_of_both(&class, k, kb, asker);
                both.is_none_or(|both| {
                    both.len() > most + 1
                        || !self.not_ruled_out(o, &both, most).into_iter().all(names)
                })
            };
            let mut unnamed = classes.iter().filter(|k| !names(k));
            let one = admits && !others.is_empty()
                || unnamed.any(|k| others.iter().any(|o| left_out(o, k)));
            // The instances met make no type past `Ty::part_limit` classes. The tested classes
            // hold them all where none passes; the passing ones alone would leave out the rest.
            match Ty::of_part(kept, members) {
                None if none_passed => whole().map(|t| candidate(t, admits)),
                met => met.map(|t| candidate(t, one)),
            }
            .map(Some)
        } else {
            // A metaclass's `__instancecheck__` may reject an instance of its class or of a
            // subclass, so a false test rules out only classes `type` or `abc.ABCMeta` made.
            if classes.iter().any(|k| project.has_custom_metaclass(k)) {
                return None;
            }
            let kept: Vec<Obj> = members
                .iter()
                .filter(|o| !is_a(&o.class))
                .map(|o| self.excluding(o, classes))
                .collect();
            if members.is_empty() || kept.as_slice() == members {
                None
            } else if kept.is_empty() {
                Some(None)
            } else {
                Ty::of_part(kept, members).map(Some)
            }
        }
    }

    /// The instances an instance `o` that is no instance of the class `k` may be once
    /// `isinstance(o, k)` holds, `None` when heki cannot list them. A subclass of `o`'s class
    /// is what the test takes. Of a project protocol `k`, `o` keeps the classes implementing it
    /// that its class or a project subclass of it derives from, and rules out the others
    /// ([`Obj::excluded`]): a call on it runs every implementation of those, and is never
    /// complete, since a class may pass the test through `__getattr__` or a library base. A
    /// class kept is one a subclass may derive from below the first class implementing the
    /// protocol too (`class Child(Mixin, Both)`), whose method then runs first. Of
    /// another project class `k`, an instance of a project class (or `None`) keeps the project
    /// subclasses of its class deriving from `k`, and `None` when there is none: a class outside
    /// the project may be both, and the annotation may be wrong, so `k` counts whole. No class
    /// listed for a protocol: nothing implementing it is of `o`'s class, and the value is of
    /// unknown class. Past `most` subclasses no type holds them (a protocol then counts
    /// whole, and [`Self::narrow`] says what the value is), so one more is all a test needs to
    /// see.
    fn also_instance_of(&self, o: &Obj, k: &str, most: usize) -> Option<Vec<Obj>> {
        let (project, kb) = (self.cx.project, self.cx.kb);
        let asker = self.cx.asker();
        if project.specializes(k, &o.class, kb) {
            return Some(vec![instance_of(k)]);
        }
        let none = o.class == "builtins.NoneType";
        if !project.is_project_class(k)
            || project.has_custom_metaclass(k)
            || resolver::of_any_class(&o.class)
            || project.is_protocol(&o.class)
        {
            return None;
        }
        let class = project.canonical(&o.class);
        if project.is_protocol(k) {
            let roots = project.protocol_implementers(k, asker)?;
            let both = (project.first_subclasses_of_both(&class, k, kb, asker)).unwrap_or_default();
            let first = self.not_ruled_out(o, &both, most);
            if first.is_empty() {
                return Some(Vec::new());
            }
            // Every instance of `o`'s class implements the protocol: the value keeps its class.
            if first == [&class] {
                return Some(vec![o.clone()]);
            }
            // Past `most` classes the protocol counts whole, and holds them all.
            if first.len() > most {
                return Some(vec![instance_of(k)]);
            }
            // A class implementing it is ruled out when no class the value may be derives from
            // it, below the classes kept too: the answers are kept per class, as `both` is.
            let may_be = |r: &String| {
                (project.first_subclasses_of_both(&class, r, kb, asker))
                    .is_none_or(|below| !self.not_ruled_out(o, &below, most).is_empty())
            };
            let excluded = Excluded::EMPTY.adding(roots.iter().filter(|r| !may_be(r)).cloned());
            return Some(vec![Obj {
                excluded,
                ..instance_of(k)
            }]);
        }
        if !none && !project.is_project_class(&class) {
            return None;
        }
        let both = project.first_subclasses_of_both(&class, k, kb, asker)?;
        let first: Vec<Obj> = (self.not_ruled_out(o, &both, most).into_iter())
            .map(|c| instance_of(c))
            .collect();
        (!first.is_empty()).then_some(first)
    }

    /// The classes of `both` the instance `o` does not rule out ([`Obj::excluded`]). Past
    /// `most + 1` classes they are the first `most + 1` whatever `o` rules out: no type holds
    /// more than `most` ([`Self::also_instance_of`]), and reading which ones `o` rules out would
    /// take every class of `both` per test.
    fn not_ruled_out<'b>(&self, o: &Obj, both: &'b [String], most: usize) -> Vec<&'b String> {
        if both.len() > most + 1 {
            return both.iter().take(most + 1).collect();
        }
        (both.iter())
            .filter(|c| !self.cx.project.rules_out(&o.excluded, c))
            .collect()
    }

    /// The instance `o` once it is known to be an instance of none of `classes`: it excludes the
    /// project subclasses of its class among them.
    fn excluding(&self, o: &Obj, classes: &[String]) -> Obj {
        let project = self.cx.project;
        let subclasses = classes.iter().filter(|k| project.is_subclass(k, &o.class));
        Obj {
            excluded: o.excluded.adding(subclasses.cloned()),
            ..o.clone()
        }
    }
}
