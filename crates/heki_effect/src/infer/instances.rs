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
    /// classes than one type holds, the tested classes stand for them whole, and the test narrows
    /// nothing where those are too many too. False drops them unless the test may fail for an
    /// instance of its class ([`ProjectDecls::may_reject_instances`]). A value left with no
    /// instance is of unknown class ([`Narrowed`]). An instance false keeps excludes the tested
    /// project subclasses of its class ([`Obj::excluded`]).
    ///
    /// A class registered with a tested one is a tested class too ([`ProjectDecls::passing`]),
    /// for false where it surely passes. What true leaves is one candidate where a class it does
    /// not name may pass: one heki does not list, or a registered one of a value of any class.
    pub(super) fn narrow(
        &self,
        t: Option<&Ty>,
        classes: &[String],
        truth: bool,
    ) -> Option<Option<Ty>> {
        let (project, kb, asker) = (self.cx.project, self.cx.kb, self.cx.asker());
        let passing = classes.iter().map(|k| project.passing(k, kb, asker));
        let passing: Vec<_> = passing.collect();
        let registered = (passing.iter().flat_map(|p| p.iter()))
            .filter_map(|(c, surely)| (c != "*" && (truth || *surely)).then_some(c));
        let mut tested: Vec<String> = classes.iter().chain(registered).cloned().collect();
        let members = t.map_or(&[][..], Ty::members);
        let most = Ty::part_limit(members);
        let past = truth && tested.len() > most.max(classes.len());
        tested.truncate(if past { classes.len() } else { usize::MAX });
        let open = past || passing.iter().any(|p| p.contains_key("*"));
        let is_a = |c: &str| {
            let listed = |k| truth && project.library_derives(c, k) == Some(true);
            (tested.iter()).any(|k| c == k || project.specializes(c, k, kb) || listed(k))
        };
        if truth {
            let candidate = |t: Ty, one: bool| t.opened_as(one.then_some(Opening::Candidate));
            let of_tested = Ty::of_members(classes.iter().map(|k| instance_of(k)));
            let whole = || Some(candidate(of_tested?, passing.iter().any(|p| !p.is_empty())));
            if members.is_empty() || members.iter().any(|o| o.open > Some(Opening::Candidate)) {
                return whole().map(Some);
            }
            let mut kept: Vec<Obj> = members.iter().filter(|o| is_a(&o.class)).cloned().collect();
            let none_passed = kept.is_empty();
            for o in members.iter().filter(|o| !is_a(&o.class)) {
                for k in &tested {
                    // A tested class heki cannot meet with an instance counts whole. Beside one
                    // that passes, the project classes that are both do, where heki lists them.
                    let both = self.also_instance_of(o, k, most).or_else(|| {
                        let both = (!none_passed)
                            .then(|| project.project_classes_of_both(&o.class, k, asker));
                        Some(self.met(o, &both??, most))
                    });
                    kept.extend(both.unwrap_or_else(|| vec![instance_of(k)]));
                }
            }
            if kept.is_empty() {
                return Some(None);
            }
            // The tested classes hold all of more instances met than `Ty::part_limit`.
            let met = Ty::of_part(kept, members).map(|t| candidate(t, open));
            met.or_else(whole).map(Some)
        } else {
            if classes.iter().any(|k| project.may_reject_instances(k)) {
                return None;
            }
            let kept: Vec<Obj> = members
                .iter()
                .filter(|o| !is_a(&o.class))
                .map(|o| self.excluding(o, &tested))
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
        let (project, kb, asker) = (self.cx.project, self.cx.kb, self.cx.asker());
        if project.specializes(k, &o.class, kb)
            || project.library_derives(k, &o.class) == Some(true)
        {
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
            let both = project.first_subclasses_of_both(&class, k, asker)?;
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
                (project.first_subclasses_of_both(&class, r, asker))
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
        let both = project.first_subclasses_of_both(&class, k, asker)?;
        Some(self.met(o, &both, most)).filter(|first| !first.is_empty())
    }

    fn met(&self, o: &Obj, both: &[String], most: usize) -> Vec<Obj> {
        let first = self.not_ruled_out(o, both, most).into_iter();
        first.map(|c| instance_of(c)).collect()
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
