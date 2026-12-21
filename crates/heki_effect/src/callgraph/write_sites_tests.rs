use super::*;
use crate::positions;
use std::path::PathBuf;

fn origin(writer: &str, path: &str, start: u32) -> OriginSite {
    OriginSite {
        writer: writer.to_owned(),
        place: Place::new(
            Path::new(path),
            Span {
                start,
                end: start + 5,
            },
        ),
    }
}

fn hop(caller: &str, callee: &str, path: &str, start: u32) -> Arc<CallHop> {
    Arc::new(CallHop {
        caller: FuncKey {
            module: "m".to_owned(),
            qualname: caller.to_owned(),
        },
        callee: callee.to_owned(),
        span: Span {
            start,
            end: start + 4,
        },
        path: PathBuf::from(path),
    })
}

fn bucket_key(attr: &str) -> BucketKey {
    BucketKey {
        class_qualname: "m.Model".to_owned(),
        attr: attr.to_owned(),
        kind: WriteKind::DirectAttr,
        key: None,
        key_from: EntryKey::Written,
        passed: false,
        through_protocol: false,
        fresh: false,
        contexts: 0,
        via_escaping: false,
        writer: "m._h".to_owned(),
        writer_host: None,
        indirect_binding: (0, 0),
    }
}

fn global_lock(name: &str) -> PropagatedLock {
    PropagatedLock::Global(format!("m.{name}"))
}

#[test]
fn object_target_all_collapses_when_all_map_to_self_and_rejects_missing_bit() {
    assert!(ObjectTarget::May(0b11).may_be_own_self());
    assert!(!ObjectTarget::All(0b11).may_be_own_self());
    assert!(ObjectTarget::All(0b1).may_be_own_self());
    assert_eq!(
        ObjectTarget::map_all(0b111, |_| 0b1),
        ObjectTarget::May(0b1)
    );
    assert_eq!(
        ObjectTarget::map_all(0b111, |b| if b == 0b100 { 0 } else { 0b1 }),
        ObjectTarget::May(0)
    );
    assert_eq!(
        ObjectTarget::map_all(0b111, |b| if b == 0b100 { 0b10 } else { 0b1 }),
        ObjectTarget::All(0b11)
    );
}

#[test]
fn origin_acc_preserves_single_arc_dedups_many_chunks_and_checks_equality() {
    let a = Arc::new(vec![origin("m._h", "m.py", 10), origin("m._h", "m.py", 20)]);
    let a_copy = Arc::new(vec![origin("m._h", "m.py", 10), origin("m._h", "m.py", 20)]);
    let b = Arc::new(vec![origin("m._h", "m.py", 99)]);
    assert!(OriginAcc::from_arc(Arc::clone(&a)).same_as(&OriginAcc::from_arc(Arc::clone(&a))));
    assert!(OriginAcc::from_arc(Arc::clone(&a)).same_as(&OriginAcc::from_arc(a_copy)));
    assert!(!OriginAcc::from_arc(Arc::clone(&a)).same_as(&OriginAcc::from_arc(b)));

    let mut single = OriginAcc::from_arc(Arc::clone(&a));
    single.push(Arc::clone(&a));
    single.extend(OriginAcc::from_arc(Arc::new(vec![
        origin("m._h", "m.py", 10),
        origin("m._h", "m.py", 20),
    ])));
    let out_single = single.into_arc();
    assert!(Arc::ptr_eq(&out_single, &a));

    let mut acc = OriginAcc::from_arc(Arc::clone(&a));
    let chunks: Vec<Arc<Vec<OriginSite>>> = (0..6u32)
        .map(|i| Arc::new(vec![origin("m._h", "m.py", 30 + i * 10)]))
        .collect();
    for c in &chunks {
        acc.push(Arc::clone(c));
    }
    acc.push(Arc::clone(&chunks[0]));
    let merged = acc.into_arc();
    let starts: Vec<u32> = merged.iter().map(|o| o.place.span.start).collect();
    assert_eq!(starts, vec![10, 20, 30, 40, 50, 60, 70, 80]);
}

#[test]
fn lock_sets_partition_fresh_and_non_fresh_and_widen_eagerly_and_monotonically() {
    let bk = bucket_key("x");
    let common = global_lock("COMMON");
    let mk_entry =
        |locks: Vec<PropagatedLock>, construction: Construction, span: u32, orig: u32| {
            BucketEntry {
                held_locks: finalize_locks(locks),
                construction,
                via_chain: vec![hop("f", "m._h", "m.py", span)],
                origins: OriginAcc::from_arc(Arc::new(vec![origin("m._h", "m.py", orig)])),
            }
        };

    // Guarded, unguarded, and fresh entries stay separate; fresh widening never strips COMMON
    // from the non-fresh entry.
    let mut c1 = WriteSiteCollector::default();
    c1.insert(
        bk.clone(),
        ObjectTarget::May(1),
        mk_entry(vec![common.clone()], Construction::No, 10, 1),
    );
    for i in 0..10u32 {
        c1.insert(
            bk.clone(),
            ObjectTarget::May(1),
            mk_entry(
                vec![global_lock(&format!("FL{i}"))],
                Construction::Yes,
                20 + i,
                100 + i,
            ),
        );
    }
    let mut widened_c1 = WidenedWriteBuckets::default();
    let partitioned = c1.finish(Facts::Body, Some(&mut widened_c1));
    assert_eq!(partitioned.len(), 2);
    let z_only = intersect_locks(&[global_lock("Z")], &[global_lock("A"), global_lock("Z")]);
    assert_eq!(z_only.as_ref(), &[global_lock("Z")]);
    let non_fresh = partitioned
        .iter()
        .find(|w| w.construction == Construction::No)
        .unwrap();
    let fresh = partitioned
        .iter()
        .find(|w| w.construction == Construction::Yes)
        .unwrap();
    assert_eq!(non_fresh.held_locks.as_ref(), std::slice::from_ref(&common));
    assert!(fresh.held_locks.is_empty());

    // Over MAX_ENTRIES_PER_GROUP distinct lock sets on a singleton receiver trigger eager
    // reduction and widen monotonically across SCC passes.
    let mut widened = WidenedWriteBuckets::default();
    let mut c2 = WriteSiteCollector::default();
    for i in 0..40u32 {
        c2.insert(
            bk.clone(),
            ObjectTarget::May(1),
            mk_entry(
                vec![common.clone(), global_lock(&format!("L{i}"))],
                Construction::No,
                10 + i,
                i,
            ),
        );
    }
    let pass1 = c2.finish(Facts::Body, Some(&mut widened));
    assert_eq!(pass1.len(), 1);
    assert_eq!(pass1[0].held_locks.as_ref(), std::slice::from_ref(&common));
    assert_eq!(pass1[0].origins.len(), 40);

    let mut c3 = WriteSiteCollector::default();
    c3.insert(
        bk.clone(),
        ObjectTarget::May(1),
        mk_entry(vec![global_lock("OTHER")], Construction::No, 50, 99),
    );
    let pass2 = c3.finish(Facts::Body, Some(&mut widened));
    assert_eq!(pass2.len(), 1);
    assert!(pass2[0].held_locks.is_empty());
}

#[test]
fn multi_bit_reduction_prunes_redundant_supersets_widens_past_eight_and_preserves_singletons() {
    let bk = bucket_key("x");
    // Nine comparable supersets of 0b011 sharing one origin prune down to 1 exact mask.
    let shared_origin = Arc::new(vec![origin("m._h", "m.py", 1)]);
    let mut comparable = WriteSiteCollector::default();
    for k in 0..9u32 {
        let mask = if k == 0 {
            0b11
        } else {
            0b11 | (1u64 << (k + 1))
        };
        comparable.insert(
            bk.clone(),
            ObjectTarget::May(mask),
            BucketEntry {
                held_locks: empty_locks(),
                construction: Construction::No,
                via_chain: vec![hop("f", "m._h", "m.py", k)],
                origins: OriginAcc::from_arc(Arc::clone(&shared_origin)),
            },
        );
    }
    let pruned = comparable.finish(Facts::Body, None);
    assert_eq!(pruned.len(), 1);
    assert_eq!(pruned[0].obj, ObjectTarget::May(0b11));

    let mut widened = WidenedWriteBuckets::default();
    let mut collector = WriteSiteCollector::default();
    for bit in 0..9u32 {
        collector.insert(
            bk.clone(),
            ObjectTarget::May(1u64 << bit),
            BucketEntry {
                held_locks: empty_locks(),
                construction: Construction::No,
                via_chain: vec![hop("f", "m._h", "m.py", bit)],
                origins: OriginAcc::from_arc(Arc::new(vec![origin("m._h", "m.py", bit)])),
            },
        );
    }
    let mut mask_union = 0u64;
    let mut idx = 100u32;
    for i in 0..7u32 {
        for j in (i + 1)..7u32 {
            let m = (1u64 << i) | (1u64 << j);
            mask_union |= m;
            collector.insert(
                bk.clone(),
                ObjectTarget::May(m),
                BucketEntry {
                    held_locks: empty_locks(),
                    construction: Construction::No,
                    via_chain: vec![hop("f", "m._h", "m.py", idx)],
                    origins: OriginAcc::from_arc(Arc::new(vec![origin("m._h", "m.py", idx)])),
                },
            );
            idx += 1;
        }
    }
    let out = collector.finish(Facts::Body, Some(&mut widened));
    let singletons: Vec<_> = out.iter().filter(|w| w.obj.is_singleton()).collect();
    let alls: Vec<_> = out
        .iter()
        .filter(|w| matches!(w.obj, ObjectTarget::All(_)))
        .collect();
    assert_eq!(singletons.len(), 9);
    assert_eq!(alls.len(), 1);
    assert_eq!(alls[0].obj, ObjectTarget::All(mask_union));

    // Next SCC pass with 1 multi-bit mask stays widened and grows monotonically.
    let mut c2 = WriteSiteCollector::default();
    c2.insert(
        bk.clone(),
        ObjectTarget::May((1 << 10) | (1 << 11)),
        BucketEntry {
            held_locks: empty_locks(),
            construction: Construction::No,
            via_chain: vec![hop("f", "m._h", "m.py", 500)],
            origins: OriginAcc::from_arc(Arc::new(vec![origin("m._h", "m.py", 500)])),
        },
    );
    let out2 = c2.finish(Facts::Body, Some(&mut widened));
    assert_eq!(out2.len(), 1);
    assert_eq!(
        out2[0].obj,
        ObjectTarget::All(mask_union | (1 << 10) | (1 << 11))
    );
}

#[test]
fn without_locations_preserves_origin_count_and_relocation_shifts_cross_file_origins() {
    let make = |shift: u32| TypedWriteSites {
        own: BTreeSet::new(),
        delegated: vec![PropagatedFieldWrite {
            class_qualname: "m.Model".to_owned(),
            attr: "x".to_owned(),
            kind: WriteKind::DirectAttr,
            key: None,
            key_from: EntryKey::Written,
            passed: false,
            through_protocol: false,
            fresh: false,
            contexts: 0,
            obj: ObjectTarget::May(1),
            construction: Construction::No,
            via_escaping: false,
            indirect_binding: (0, 0),
            held_locks: empty_locks(),
            via_chain: vec![hop("caller", "helper._h", "caller.py", 100)],
            origins: Arc::new(vec![
                origin("helper._h", "helper.py", 10 + shift),
                origin("helper._h", "helper.py", 30 + shift),
            ]),
        }],
    };
    let before = make(0);
    let shifted = make(5);
    let zeroed_before = before.clone().without_locations();
    let zeroed_shifted = shifted.clone().without_locations();
    assert_eq!(zeroed_before.delegated[0].origins.len(), 2);
    assert_eq!(zeroed_before, zeroed_shifted);

    let reloc = positions::relocation(
        Path::new("helper.py"),
        &before.delegated[0].origins,
        &shifted.delegated[0].origins,
    )
    .expect("monotonic shift produces relocation");
    let moved = positions::relocated(
        &before,
        Path::new("caller.py"),
        Path::new("helper.py"),
        &reloc,
    )
    .expect("relocation succeeds")
    .expect("origins in helper.py moved");
    assert_eq!(moved, shifted);
}

#[test]
fn join_facts_in_keeps_widened_run_monotonic_across_scc_passes() {
    let mut widened = WidenedWriteBuckets::default();
    let mut pass1: BTreeSet<TypedFieldWrite> = (0..10u32)
        .map(|i| TypedFieldWrite {
            class_qualname: "m.Model".to_owned(),
            attr: "x".to_owned(),
            kind: WriteKind::DirectAttr,
            fresh: false,
            obj_params: 1u64 << i,
        })
        .collect();
    join_facts_in(&mut pass1, Facts::Body, Some(&mut widened));
    assert_eq!(pass1.len(), 1);
    assert_eq!(pass1.iter().next().unwrap().obj_params, (1u64 << 10) - 1);

    let mut pass2 = BTreeSet::from([
        TypedFieldWrite {
            class_qualname: "m.Model".to_owned(),
            attr: "x".to_owned(),
            kind: WriteKind::DirectAttr,
            fresh: false,
            obj_params: 1u64 << 12,
        },
        TypedFieldWrite {
            class_qualname: "m.Model".to_owned(),
            attr: "x".to_owned(),
            kind: WriteKind::DirectAttr,
            fresh: false,
            obj_params: 1u64 << 13,
        },
    ]);
    join_facts_in(&mut pass2, Facts::Body, Some(&mut widened));
    assert_eq!(pass2.len(), 1);
    assert_eq!(
        pass2.iter().next().unwrap().obj_params,
        ((1u64 << 10) - 1) | (1u64 << 12) | (1u64 << 13)
    );
}

#[test]
fn own_site_insert_and_template_chain_selection_cover_merge_paths() {
    let owner = FuncKey {
        module: "m".to_owned(),
        qualname: "_w".to_owned(),
    };
    let mut s = EffectSummary::default();
    let mk = |chain: SharedChain, start: u32, construction: Construction| TypedFieldWriteSite {
        via_chain: chain,
        ..TypedFieldWriteSite::direct(
            "m.Model".to_owned(),
            "x".to_owned(),
            WriteKind::IndirectHelper,
            Place::new(
                Path::new("m.py"),
                Span {
                    start,
                    end: start + 1,
                },
            ),
            1,
            false,
            None,
            construction,
            false,
            EntryKey::Written,
        )
    };
    // Self-origin own site is ignored.
    insert_own_site(
        &mut s,
        &owner,
        mk(vec![hop("_w", "m._w", "m.py", 1)], 1, Construction::No),
    );
    assert!(s.typed_field_write_sites.own.is_empty());
    // Same span with longer chain then shorter chain and differing construction replaces & joins.
    let long = vec![
        hop("_w", "m._mid", "m.py", 10),
        hop("_w", "m._mut", "m.py", 10),
    ];
    let short = vec![hop("_w", "m._mut", "m.py", 10)];
    insert_own_site(&mut s, &owner, mk(long.clone(), 10, Construction::Yes));
    insert_own_site(&mut s, &owner, mk(short.clone(), 10, Construction::No));
    assert_eq!(s.typed_field_write_sites.own.len(), 1);
    assert_eq!(
        s.typed_field_write_sites
            .own
            .iter()
            .next()
            .unwrap()
            .via_chain
            .len(),
        1
    );
    // Same span with shorter chain then longer chain updates construction in place.
    let mut s2 = EffectSummary::default();
    insert_own_site(&mut s2, &owner, mk(short.clone(), 10, Construction::Yes));
    insert_own_site(&mut s2, &owner, mk(long.clone(), 10, Construction::No));
    assert_eq!(
        s2.typed_field_write_sites
            .own
            .iter()
            .next()
            .unwrap()
            .construction,
        Construction::No
    );
    // Template grouping picks the shorter chain even when it appears at a later span.
    let mut s3 = EffectSummary::default();
    insert_own_site(&mut s3, &owner, mk(long, 10, Construction::No));
    insert_own_site(&mut s3, &owner, mk(short, 20, Construction::No));
    let tmpls = build_own_templates(false, false, &owner, &s3, &s3);
    assert_eq!(tmpls.len(), 1);
    assert_eq!(tmpls[0].via_chain.len(), 1);
}
