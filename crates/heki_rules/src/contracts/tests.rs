use super::*;

fn index(texts: &[&str]) -> NamespaceIndex {
    NamespaceIndex::of(texts.iter().map(|t| DottedPattern::new(t, "test").unwrap()))
}

/// The index answers as each pattern's `matches_def` does, whatever the pattern's shape.
#[test]
fn names_what_a_pattern_names() {
    let cases: &[(&[&str], &str, &str)] = &[
        (&["pkg.cfg:DEBUG"], "pkg.cfg", "DEBUG"),
        (&["pkg.cfg:DEBUG", "pkg.cfg:DEBUG"], "pkg.cfg", "DEBUG"),
        (&["pkg.cfg:DEBUG"], "pkg.cfg", "OTHER"),
        (&["pkg.cfg:DEBUG"], "pkg.other", "DEBUG"),
        (&["pkg.cfg:DEB*"], "pkg.cfg", "DEBUG"),
        (&["pkg.cfg:DEB*", "pkg.cfg:DEB*"], "pkg.cfg", "OTHER"),
        (&["pkg.*:DEBUG"], "pkg.cfg", "DEBUG"),
        (&["pkg.*:DEBUG"], "other.cfg", "DEBUG"),
        (&["pkg.cfg.*:*"], "pkg.cfg", "ANY"),
        (&["DEBUG"], "pkg.cfg", "DEBUG"),
        (&["DEBUG", "DEBUG"], "pkg.cfg", "DEBUG"),
        (&["pkg.cfg:_Cls__x"], "pkg.cfg", "Cls.__x"),
        (&["pkg.cfg:Cls.__x"], "pkg.cfg", "_Cls__x"),
    ];
    for (texts, module, name) in cases {
        let fqn = format!("{module}.{name}");
        let expected = (texts.iter()).any(|t| {
            DottedPattern::new(t, "test")
                .unwrap()
                .matches_def(&fqn, name)
        });
        assert_eq!(
            index(texts).names(module, name),
            expected,
            "{texts:?} {fqn}"
        );
    }
    assert!(index(&[]).is_empty());
    assert!(!index(&["pkg.cfg:DEBUG"]).is_empty());
}

#[test]
fn boundary_reaches_indexes_literal_scopes_and_exclusions() {
    let mut cfg = HekiConfig::default();
    let mut scopes: Vec<ScopeEntry> = (0..1_000)
        .map(|i| ScopeEntry::from(format!("mod_{i}").as_str()))
        .collect();
    scopes.push(ScopeEntry::from("pkg.mod"));
    scopes.push(ScopeEntry::from("TargetCls"));
    scopes.push(ScopeEntry::from("other.sub.Holder"));
    scopes.push(ScopeEntry::from("glob.*"));
    let exclude = vec![FunctionEntry::Pattern("mod_42".to_owned())];
    cfg.effect_boundaries.push(heki_env::EffectBoundaryRule {
        scopes,
        exclude,
        ..heki_env::EffectBoundaryRule::default()
    });
    let decls = ProjectDecls::default();
    let key = |module: &str, qualname: &str| FuncKey {
        module: module.to_owned(),
        qualname: qualname.to_owned(),
    };
    assert!(boundary_reaches(&cfg, &decls, &[key("pkg.mod", "f")]));
    assert!(!boundary_reaches(&cfg, &decls, &[key("pkg.mod.sub", "f")]));
    assert!(boundary_reaches(
        &cfg,
        &decls,
        &[key("any.file", "TargetCls.run")]
    ));
    assert!(boundary_reaches(
        &cfg,
        &decls,
        &[key("any.file", "Outer.TargetCls.run")]
    ));
    assert!(boundary_reaches(
        &cfg,
        &decls,
        &[key("other.sub", "Holder.run")]
    ));
    assert!(boundary_reaches(&cfg, &decls, &[key("glob.item", "f")]));
    assert!(!boundary_reaches(&cfg, &decls, &[key("mod_42", "f")]));
    let many: Vec<FuncKey> = (0..1_000)
        .map(|i| key(&format!("miss_{i}"), "work"))
        .collect();
    assert!(!boundary_reaches(&cfg, &decls, &many));
}
