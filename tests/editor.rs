use hyper_java_lsp::JavaFacts;
use hyper_lsp_core::{editor::*, shared::Runtime, *};
use std::sync::Arc;
const API: &str = "file:///fixture/Api.java";
const USE: &str = "file:///fixture/Caller.java";
const SRC: &str = "class Caller { Api api; void go(Long id){ api.run(id); } }";
fn saved(uri: &str, text: &str) -> Change {
    Change::Saved {
        uri: uri.into(),
        text: text.into(),
    }
}
#[test]
fn draft_signature_reaches_caller() {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[
        saved(API, "interface Api { void run(Long id); }"),
        saved(USE, SRC),
    ])
    .unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let query = |action| {
        e.run(
            e.query(
                "id",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                action,
                20,
            ),
            &c,
        )
    };
    let pos = position(SRC, SRC.find("id);").unwrap()).unwrap();
    let sig = || query(Action::SignatureHelp(pos));
    let diagnostics = || query(Action::Diagnostics(Scope::File));
    assert!(diagnostics().items.is_empty());
    let old = sig();
    assert!(
        matches!(&old.items[..],[Entry::SignatureHelp{signatures,..}] if signatures==&["run(Long)"])
    );
    rt.apply(&[Change::Edit {
        session: "S".into(),
        document: Document {
            uri: API.into(),
            version: 2,
        },
        text: "interface Api { void run(String id); }".into(),
    }])
    .unwrap();
    assert_eq!(e.revalidate(&old, &c), Err(Status::Stale));
    assert!(
        matches!(&sig().items[..],[Entry::SignatureHelp{signatures,..}] if signatures==&["run(String)"])
    );
    let at = position(SRC, SRC.find("run(").unwrap() + 2).unwrap();
    let members = query(Action::Completion {
        position: at,
        trigger: None,
    });
    assert!(
        matches!(&members.items[..],[Entry::Completion{label,replace,..}] if label=="run(String)" && replace.expected=="run" && replace.insert=="run"),
        "{:?}",
        members.items
    );
    let errors = diagnostics();
    assert!(
        matches!(&errors.items[..],[Entry::Diagnostic{rule,..}] if rule=="java.argument.type"),
        "{:?}",
        errors.items
    );
    assert_eq!(facts.parses(), 3);
    rt.apply(&[Change::Edit {
        session: "S".into(),
        document: Document {
            uri: API.into(),
            version: 3,
        },
        text: "interface Api { void run(Long id); }".into(),
    }])
    .unwrap();
    assert!(diagnostics().items.is_empty());
}

#[test]
#[ignore = "requires local authorized source snapshot"]
fn user_service_draft() {
    let (api, caller) = user_sources();
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[
        saved(API, &api),
        saved(USE, &caller),
        saved(BASE, &base_controller()),
    ])
    .unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let query = |action| {
        e.run(
            e.query(
                "id",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                action,
                20,
            ),
            &c,
        )
    };
    let pos = Position {
        line: 107,
        character: 42,
    };
    for (line, name, argument, index) in [
        (85, "importUser", "operName", 2),
        (242, "insertUserAuth", "roleIds", 1),
    ] {
        let character = caller.lines().nth(line).unwrap().find(argument).unwrap() as u32;
        let page = query(Action::SignatureHelp(Position {
            line: line as u32,
            character,
        }));
        assert!(
            matches!(&page.items[..],[Entry::SignatureHelp{signatures,active_signature,active_parameter}] if signatures[*active_signature].starts_with(name)&&*active_parameter==Some(index)),
            "{name} {:?}",
            page.items
        );
    }
    let old = query(Action::Hover(pos));
    assert!(
        matches!(&old.items[..],[Entry::Hover{source,signature,..}] if source.range.start.line==51&&signature=="selectUserById(Long)"),
        "{:?}",
        old.items
    );
    let change = api.replace(
        "selectUserById(Long userId)",
        "selectUserById(String userId)",
    );
    assert_ne!(api, change);
    rt.apply(&[Change::Edit {
        session: "S".into(),
        document: Document {
            uri: API.into(),
            version: 2,
        },
        text: change.into(),
    }])
    .unwrap();
    assert_eq!(e.revalidate(&old, &c), Err(Status::Stale));
    let page = query(Action::Diagnostics(Scope::File));
    let lines = page
        .items
        .iter()
        .filter_map(|i| {
            if let Entry::Diagnostic { location, .. } = i {
                Some(location.range.start.line)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(lines, [107, 225]);
    let Entry::Diagnostic {
        id,
        location,
        fix_ids,
        ..
    } = &page.items[0]
    else {
        panic!()
    };
    let fixes = query(Action::CodeActions {
        diagnostic_id: id.clone(),
        range: location.range,
    });
    let [
        Entry::CodeAction {
            id: fix_id, edits, ..
        },
    ] = &fixes.items[..]
    else {
        panic!("missing conversion")
    };
    assert!(fix_ids.contains(fix_id));
    assert_eq!(
        apply_edits(&caller, edits).unwrap(),
        caller.replacen(
            "selectUserById(userId)",
            "selectUserById(java.lang.String.valueOf(userId))",
            1
        )
    );
    assert_eq!(facts.parses(), 4);
    let edited = api.replace(
        "Boolean isUpdateSupport, String operName",
        "Boolean isUpdateSupport, Long operName",
    );
    assert_ne!(api, edited);
    rt.apply(&[Change::Edit {
        session: "S".into(),
        document: Document {
            uri: API.into(),
            version: 3,
        },
        text: edited.into(),
    }])
    .unwrap();
    assert_eq!(e.revalidate(&page, &c), Err(Status::Stale));
    let report = query(Action::Diagnostics(Scope::File));
    let [
        Entry::Diagnostic {
            location,
            related,
            fix_ids,
            ..
        },
    ] = &report.items[..]
    else {
        panic!("{:?}", report.items)
    };
    assert_eq!(location.range.start.line, 85);
    assert_eq!(
        &caller[byte_offset(&caller, location.range.start).unwrap()
            ..byte_offset(&caller, location.range.end).unwrap()],
        "operName"
    );
    assert_eq!(related[0].range.start.line, 215);
    assert!(fix_ids.is_empty());
    assert_eq!(facts.parses(), 5);
}

#[test]
fn unresolved_and_ambiguous_members_are_not_type_errors() {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(USE, SRC)]).unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let diagnostics = || {
        e.run(
            e.query(
                "affected",
                None,
                Action::Diagnostics(Scope::Affected(vec![Document {
                    uri: USE.into(),
                    version: 1,
                }])),
                1,
            ),
            &c,
        )
    };
    let missing = diagnostics();
    assert_eq!(missing.status, Status::Partial);
    assert!(missing.items.is_empty());
    rt.apply(&[saved(
        API,
        "interface Api { void run(String x); void run(Long x); }",
    )])
    .unwrap();
    assert!(diagnostics().items.is_empty());
    let query = || {
        e.query(
            "members",
            Some(Document {
                uri: USE.into(),
                version: 1,
            }),
            Action::Completion {
                position: position(SRC, SRC.find("run(").unwrap()).unwrap(),
                trigger: Some('.'),
            },
            1,
        )
    };
    let first = e.run(query(), &c);
    assert_eq!(first.items.len(), 1);
    let second = e.run(first.next.unwrap(), &c);
    assert!(matches!(&second.items[..],[Entry::Completion{label,..}] if label=="run(Long)"));
    let ticket = query();
    c.cancel();
    assert_eq!(e.run(ticket, &c).status, Status::Cancelled);
}

#[test]
fn boxed_argument_mismatch_uses_resolved_types() {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[
        saved(USE, &SRC.replace("Long id", "Integer id")),
        saved(API, "interface Api {void run(Boolean b);}"),
    ])
    .unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let page = e.run(
        e.query("project", None, Action::Diagnostics(Scope::Project), 20),
        &Cancellation::default(),
    );
    assert_eq!(page.items.len(), 1);
}

#[test]
fn inherited_overload_and_shadowed_fields_do_not_mislead() {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(API,"interface Base { void run(Long x); } interface Api extends Base { void run(String x); }"),saved(USE,SRC)]).unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let query = |action| {
        e.run(
            e.query(
                "s",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                action,
                20,
            ),
            &Cancellation::default(),
        )
    };
    let a = query(Action::Diagnostics(Scope::File));
    let text = "class C { Api api; void f(Other api){ api.ru } }";
    rt.apply(&[saved(USE, text)]).unwrap();
    let b = query(Action::Completion {
        position: position(text, text.find("ru }").unwrap() + 2).unwrap(),
        trigger: None,
    });
    assert_eq!((a.status, b.status), (Status::Partial, Status::Partial));
    assert_eq!((a.items.len(), b.items.len()), (0, 0));
    rt.apply(&[saved(
        "file:///fixture/Other.java",
        "class Other { public void rush(){} }",
    )])
    .unwrap();
    let page = query(Action::Completion {
        position: position(text, text.find("ru }").unwrap() + 2).unwrap(),
        trigger: None,
    });
    assert!(matches!(&page.items[..],[Entry::Completion{label,..}] if label=="rush()"));
}

#[test]
fn source_type_completion_adds_only_the_selected_import() {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    let src = "package demo;\r\nimport java.util.Map; // keep\r\nclass Caller { Arr names; }\r\n";
    rt.apply(&[
        saved(USE, src),
        saved(
            "file:///fixture/a/ArrayList.java",
            "package a; public class ArrayList {}",
        ),
        saved(
            "file:///fixture/b/ArrayList.java",
            "package b; public class ArrayList {}",
        ),
        saved(
            "file:///fixture/c/ArrayList.java",
            "package c; /* public */ class ArrayList {}",
        ),
    ])
    .unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let ticket = e.query(
        "types",
        Some(Document {
            uri: USE.into(),
            version: 1,
        }),
        Action::Completion {
            position: position(src, src.find(" names").unwrap()).unwrap(),
            trigger: None,
        },
        1,
    );
    let a = e.run(ticket, &c);
    assert_eq!(a.items.len(), 1);
    let b = e.run(a.next.unwrap(), &c);
    assert!(b.next.is_none());
    for (page, package) in [(a.items, "a"), (b.items, "b")] {
        let [
            Entry::Completion {
                qualified_name,
                replace,
                imports,
                ..
            },
        ] = &page[..]
        else {
            panic!()
        };
        assert_eq!(qualified_name, &format!("{package}.ArrayList"));
        let edits = [replace.clone(), imports[0].clone()];
        assert_eq!(
            apply_edits(src, &edits).unwrap(),
            format!(
                "package demo;\r\nimport java.util.Map; // keep\r\nimport {package}.ArrayList;\r\nclass Caller {{ ArrayList names; }}\r\n"
            )
        );
    }
}

#[test]
fn import_collision_preserves_selected_owner() {
    for (src, package) in [
        (
            "package demo; import b.ArrayList; class Caller { Arr x; }",
            "demo",
        ),
        (
            "package demo; class ArrayList {} class Caller { Arr x; }",
            "a",
        ),
        ("package demo; class Caller<ArrayList> { Arr x; }", "a"),
        (
            "package demo; class Caller { class ArrayList{} Arr x; }",
            "a",
        ),
    ] {
        let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
        let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
        rt.apply(&[
            saved(USE, src),
            saved(
                API,
                &format!("package {package}; public class ArrayList {{}}"),
            ),
        ])
        .unwrap();
        let p = facts.provider(rt.session("S").unwrap());
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        let epoch = || h.revision();
        let e = Editor::new(&h, "S", &epoch, Some(&p));
        let t = e.query(
            "types",
            Some(Document {
                uri: USE.into(),
                version: 1,
            }),
            Action::Completion {
                position: position(src, src.find(" x;").unwrap()).unwrap(),
                trigger: None,
            },
            20,
        );
        let result = e.run(t, &Cancellation::default());
        let name = format!("{package}.ArrayList");
        assert!(result.items.iter().any(|i|matches!(i,Entry::Completion{qualified_name,replace,imports,..} if *qualified_name==name&&replace.insert==name&&imports.is_empty())),"{src}");
    }
}

#[test]
fn manual_format() {
    let src = "class Caller {\r\nvoid f() {\r\nString s = \"}\"; // {\r\nString t = \"\"\"\r\n   }\r\n  \"\"\";\r\n}\r\n}\r\n";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(USE, src)]).unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let format = |selection, style: &str| {
        e.run(
            e.query(
                "fmt",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                Action::Format {
                    selection,
                    style: style.into(),
                    newline: "\r\n".into(),
                },
                20,
            ),
            &c,
        )
    };
    let page = format(None, "default");
    assert_eq!(page.status, Status::Partial);
    let [Entry::Format { edits, .. }] = &page.items[..] else {
        panic!("{:?}", page.status)
    };
    assert_eq!(
        edits
            .iter()
            .map(|e| (e.range.start.line, e.insert.len()))
            .collect::<Vec<_>>(),
        [(1, 4), (2, 8), (3, 8), (6, 4)]
    );
    assert_eq!(
        apply_edits(src, edits).unwrap(),
        "class Caller {\r\n    void f() {\r\n        String s = \"}\"; // {\r\n        String t = \"\"\"\r\n   }\r\n  \"\"\";\r\n    }\r\n}\r\n"
    );
    let selection = Range {
        start: Position {
            line: 2,
            character: 0,
        },
        end: Position {
            line: 3,
            character: 0,
        },
    };
    let page = format(Some(selection), "default");
    assert!(
        matches!(&page.items[..],[Entry::Format{edits,..}] if edits.len()==1 && edits[0].range.start.line==2)
    );
    assert_eq!(format(None, "unknown").status, Status::Unsupported);
    rt.apply(&[saved(USE, "class Caller {}")]).unwrap();
    assert_eq!(e.revalidate(&page, &c), Err(Status::Stale));
}

#[test]
#[ignore = "requires authorized local RuoYi source"]
fn ruoyi_format_selection() {
    let original=std::fs::read_to_string("target/real/RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981/ruoyi-system/src/main/java/com/ruoyi/system/service/ISysUserService.java").unwrap();
    let changed = original.replacen(
        "    public SysUser selectUserById(",
        "  public SysUser selectUserById(",
        1,
    );
    assert_ne!(changed, original);
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(API, &changed)]).unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let format = |character| {
        let selection = Some(Range {
            start: Position {
                line: 51,
                character,
            },
            end: Position {
                line: 52,
                character: 0,
            },
        });
        e.run(
            e.query(
                "fmt",
                Some(Document {
                    uri: API.into(),
                    version: 1,
                }),
                Action::Format {
                    selection,
                    style: "default".into(),
                    newline: "\n".into(),
                },
                20,
            ),
            &Cancellation::default(),
        )
    };
    assert!(format(1).items.is_empty());
    let page = format(0);
    let [Entry::Format { edits, .. }] = &page.items[..] else {
        panic!("{:?}", page.status)
    };
    assert_eq!(edits.len(), 1);
    assert_eq!(apply_edits(&changed, edits).unwrap(), original);
}

#[test]
fn signature_tracks_nested_arguments() {
    let src = "class Caller { Api api; void go(Long id){ api.save(\"😀,)\", api.id(id),\n /*,)*/ id); } }";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[
        saved(
            API,
            "interface Api { void save(Long x); void save(String s,Long x,Long y); Long id(Long x); }",
        ),
        saved(USE, src),
    ])
    .unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let at = |needle: &str| {
        e.run(
            e.query(
                "sig",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                Action::SignatureHelp(position(src, src.find(needle).unwrap()).unwrap()),
                20,
            ),
            &Cancellation::default(),
        )
    };
    for (needle, param, signature) in [
        (")\"", 0, "save(String,Long,Long)"),
        ("api.id", 1, "save(String,Long,Long)"),
        ("id),", 0, "id(Long)"),
        ("id);", 2, "save(String,Long,Long)"),
    ] {
        let page = at(needle);
        assert!(
            matches!(&page.items[..],[Entry::SignatureHelp{signatures,active_parameter,active_signature}] if signatures[*active_signature]==signature && *active_parameter==Some(param)),
            "{needle}"
        );
    }
    assert!(at("; }").items.is_empty());
    assert_eq!(facts.parses(), 2);
}

#[test]
fn main_does_not_offer_test_only_members() {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let main = "file:///fixture/app/src/main/java/Caller.java";
    let test = "file:///fixture/app/src/test/java/CallerTest.java";
    rt.apply(&[
        saved(
            "file:///fixture/app/pom.xml",
            "<project><groupId>g</groupId><artifactId>app</artifactId></project>",
        ),
        saved(
            "file:///fixture/app/src/test/java/Api.java",
            "interface Api { void run(Long id); }",
        ),
        saved(main, SRC),
        saved(test, SRC),
    ])
    .unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let pos = position(SRC, SRC.find("run(").unwrap()).unwrap();
    for action in [
        Action::Completion {
            position: pos,
            trigger: Some('.'),
        },
        Action::Hover(pos),
    ] {
        for (uri, count) in [(main, 0), (test, 1)] {
            let page = e.run(
                e.query(
                    "member",
                    Some(Document {
                        uri: uri.into(),
                        version: 1,
                    }),
                    action.clone(),
                    20,
                ),
                &Cancellation::default(),
            );
            assert_eq!(page.status, Status::Partial);
            assert_eq!(page.items.len(), count, "{uri}");
        }
    }
}

#[test]
fn explicit_maven_test_artifacts() {
    for (artifact, expected) in [
        ("", 0),
        ("<type>test-jar</type>", 1),
        ("<classifier>tests</classifier>", 1),
    ] {
        let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
        let java = JavaFacts::install(&rt, 4_000_000).unwrap();
        let test = "file:///fixture/app/src/test/java/CallerTest.java";
        rt.apply(&[
            saved("file:///fixture/app/pom.xml",&format!("<project><groupId>g</groupId><artifactId>app</artifactId><dependencies><dependency><groupId>g</groupId><artifactId>lib</artifactId><scope>test</scope>{artifact}</dependency></dependencies></project>")),
            saved("file:///fixture/lib/pom.xml","<project><groupId>g</groupId><artifactId>lib</artifactId></project>"),
            saved("file:///fixture/lib/src/test/java/Api.java","interface Api { void run(Long id); }"),
            saved(test,SRC)
        ]).unwrap();
        let p = java.provider(rt.session("S").unwrap());
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        let epoch = || h.revision();
        let e = Editor::new(&h, "S", &epoch, Some(&p));
        let pos = position(SRC, SRC.find("run(").unwrap()).unwrap();
        let page = e.run(
            e.query(
                "call",
                Some(Document {
                    uri: test.into(),
                    version: 1,
                }),
                Action::Hover(pos),
                20,
            ),
            &Cancellation::default(),
        );
        assert_eq!(page.items.len(), expected, "{artifact}");
        let request: Request = serde_json::from_value(serde_json::json!({
            "contract":"H1","operation":"definition","workspaceId":"W","sessionId":"S",
            "revision":h.revision(),"requestId":"def","document":{"uri":test,"version":1},
            "position":pos,"limit":10
        }))
        .unwrap();
        let definition = collect(&p, &h, &request, &Cancellation::default());
        assert_eq!(
            definition.items.len(),
            expected,
            "{artifact} {definition:?}"
        );
    }
}

#[test]
#[ignore = "requires authorized RuoYi source"]
fn inherited_source_ruoyi() {
    let root =
        std::path::Path::new("target/real/RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981");
    let src =
        std::fs::read_to_string(root.join(
            "ruoyi-admin/src/main/java/com/ruoyi/web/controller/system/SysUserController.java",
        ))
        .unwrap();
    let base =
        std::fs::read_to_string(root.join(
            "ruoyi-common/src/main/java/com/ruoyi/common/core/controller/BaseController.java",
        ))
        .unwrap();
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(USE, &src), saved(API, &base)]).unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let query = |action| {
        e.run(
            e.query(
                "id",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                action,
                20,
            ),
            &c,
        )
    };
    for (line, name, target, column) in [(62, "startPage", 52, 19), (181, "getUserId", 181, 16)] {
        let character = src.lines().nth(line).unwrap().find(name).unwrap() as u32;
        let pos = Position {
            line: line as u32,
            character,
        };
        let hover = query(Action::Hover(pos));
        assert!(
            matches!(&hover.items[..],[Entry::Hover{source,..}] if source.document.uri==API && source.range.start.line==target && source.range.start.character==column),
            "{name} {:?}",
            hover.items
        );
        let help = query(Action::SignatureHelp(Position {
            line: pos.line,
            character: character + name.len() as u32 + 1,
        }));
        assert!(
            matches!(&help.items[..],[Entry::SignatureHelp{signatures,..}] if signatures==&[format!("{name}()")])
        );
    }
    assert!(
        query(Action::Hover(Position {
            line: 154,
            character: 48
        }))
        .items
        .is_empty()
    );
}

#[test]
fn inherited_source_draft() {
    let src = "package app; import lib.Base; class Child extends Base { void f(Long id){ run(id); hidden(); local(); } void local(){} Other o=new Other(){ void go(){this.zero();} }; }";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(USE,src),saved(API,"package lib; public class Base { protected void run(Long id){} public void zero(){} private void hidden(){} public void local(){} }"),saved("file:///fixture/Wrong.java","package other; public class Base { public void run(Long id){} }")]).unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let at = |needle: &str| position(src, src.find(needle).unwrap()).unwrap();
    let query = |action| {
        e.run(
            e.query(
                "call",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                action,
                20,
            ),
            &c,
        )
    };
    assert!(query(Action::Hover(at("zero()"))).items.is_empty());
    let old = query(Action::Hover(at("run(")));
    assert!(matches!(&old.items[..],[Entry::Hover{source,..}] if source.document.uri==API));
    assert!(query(Action::Hover(at("hidden("))).items.is_empty());
    assert!(
        matches!(&query(Action::Hover(at("local("))).items[..],[Entry::Hover{source,..}] if source.document.uri==USE)
    );
    rt.apply(&[Change::Edit {
        session: "S".into(),
        document: Document {
            uri: API.into(),
            version: 2,
        },
        text: "package lib; public class Base { protected void run(String id){} }".into(),
    }])
    .unwrap();
    assert_eq!(e.revalidate(&old, &c), Err(Status::Stale));
    assert!(query(Action::Hover(at("run("))).items.is_empty());
    assert!(
        matches!(&query(Action::SignatureHelp(at("id);"))).items[..],[Entry::SignatureHelp{signatures,..}] if signatures==&["run(String)"])
    );
}

#[test]
fn authorized_project_indent() {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let uri = "file:///fixture/src/C.generated.java";
    let config = "file:///fixture/src/.editorconfig";
    let src = "class C {\nvoid f() {}\n}\n";
    rt.apply(&[
        saved(uri, src),
        saved(
            "file:///fixture/.editorconfig",
            "root=true\n[*]\nindent_size=3\n",
        ),
        saved(config, "[*.java]\nindent_size=2\n[*.js]\nindent_size=8\n"),
    ])
    .unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let format = || {
        e.run(
            e.query(
                "fmt",
                Some(Document {
                    uri: uri.into(),
                    version: 1,
                }),
                Action::Format {
                    selection: None,
                    style: "default".into(),
                    newline: "\n".into(),
                },
                20,
            ),
            &c,
        )
    };
    let first = format();
    let result = |page: &hyper_lsp_core::editor::Page| {
        let [Entry::Format { edits, .. }] = &page.items[..] else {
            panic!("{:?}", page.status)
        };
        apply_edits(src, edits).unwrap()
    };
    assert_eq!(result(&first), "class C {\n  void f() {}\n}\n");
    rt.apply(&[saved(config, "[*.java]\nindent_style=tab\n")])
        .unwrap();
    assert_eq!(e.revalidate(&first, &c), Err(Status::Stale));
    assert_eq!(result(&format()), "class C {\n\tvoid f() {}\n}\n");
    rt.apply(&[saved(config, "[*.js]\nindent_size=1\n")])
        .unwrap();
    assert_eq!(result(&format()), "class C {\n   void f() {}\n}\n");
    rt.apply(&[saved(config, "root=true\n[*.js]\nindent_size=1\n")])
        .unwrap();
    assert_eq!(result(&format()), "class C {\n    void f() {}\n}\n");
    rt.apply(&[saved(config, "[*.java]\nindent_size=0\n")])
        .unwrap();
    assert_eq!(format().status, Status::Unsupported);
    rt.apply(&[saved(config, "[*.generated.java]\nindent_size=2\n")])
        .unwrap();
    assert_eq!(result(&format()), "class C {\n  void f() {}\n}\n");
    rt.apply(&[saved(
        config,
        "[*.java]\nindent_style=tab\nindent_size=2\ntab_width=4",
    )])
    .unwrap();
    assert_eq!(format().status, Status::Unsupported);
    rt.apply(&[saved(config, "[*.*.java]\nindent_size=2")])
        .unwrap();
    assert_eq!(format().status, Status::Unsupported);
}

#[test]
fn indentation_budget_is_atomic() {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(240_000))).unwrap();
    let java = JavaFacts::install(&rt, 65536).unwrap();
    let src = format!("class Caller {{\n{}\n}}", "void f() {}\n".repeat(1000));
    rt.apply(&[
        saved(USE, &src),
        saved("file:///fixture/.editorconfig", "[*.java]\nindent_size=256"),
    ])
    .unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 65536).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let page = e.run(
        e.query(
            "fmt",
            Some(Document {
                uri: USE.into(),
                version: 1,
            }),
            Action::Format {
                selection: None,
                style: "default".into(),
                newline: "\n".into(),
            },
            20,
        ),
        &Cancellation::default(),
    );
    assert_eq!(page.status, Status::BudgetExceeded);
    assert!(page.items.is_empty());
}

#[test]
#[ignore = "requires authorized RuoYi source"]
fn applied_receiver_ruoyi() {
    let root =
        std::path::Path::new("target/real/RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981");
    let src =
        std::fs::read_to_string(root.join(
            "ruoyi-admin/src/main/java/com/ruoyi/web/controller/system/SysUserController.java",
        ))
        .unwrap();
    let util = std::fs::read_to_string(
        root.join("ruoyi-common/src/main/java/com/ruoyi/common/utils/poi/ExcelUtil.java"),
    )
    .unwrap();
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(USE, &src), saved(API, &util)]).unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let query = |action| {
        e.run(
            e.query(
                "call",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                action,
                20,
            ),
            &Cancellation::default(),
        )
    };
    let offset = src.find("importExcel(file").unwrap();
    let page = query(Action::Completion {
        position: position(&src, offset + 8).unwrap(),
        trigger: None,
    });
    assert_eq!(page.items.len(), 3, "{:?}", page.items);
    for item in &page.items {
        assert!(
            matches!(item,Entry::Completion{type_name:Some(t),..} if t=="java.util.List<com.ruoyi.common.core.domain.entity.SysUser>"),
            "{item:?}"
        );
    }
    let page = query(Action::SignatureHelp(position(&src, offset + 12).unwrap()));
    assert!(
        matches!(&page.items[..],[Entry::SignatureHelp{signatures,active_signature,..}] if signatures.len()==3&&signatures[*active_signature]=="importExcel(java.io.InputStream)")
    );
}

#[test]
fn applied_receiver_is_not_erased() {
    let src = "package app; import store.Box; class Caller extends Box<Long> { Box<Long> a; Box<fake.Long> b; void f(Long id){ a.put(id); b.put(id); a.hide(id); a.shadow(id);  put(id); } }";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(USE,src),saved(API,"package store; public class Box<T> { public T put(T x){return x;} private T hide(T x){return x;} public <T> T shadow(T x){return x;} }"),saved("file:///fixture/Fake.java","package other; public interface Box<T> { T put(T x); }")]).unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let at = |needle: &str| position(src, src.find(needle).unwrap() + 2).unwrap();
    let query = |action| {
        e.run(
            e.query(
                "call",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                action,
                20,
            ),
            &Cancellation::default(),
        )
    };
    assert!(
        matches!(&query(Action::Hover(at("a.put"))).items[..],[Entry::Hover{source,signature,..}] if source.document.uri==API&&signature=="put(Long)")
    );
    assert!(
        matches!(&query(Action::Hover(at("  put"))).items[..],[Entry::Hover{source,signature,..}] if source.document.uri==API&&signature=="put(Long)")
    );
    for negative in ["b.put", "a.hide", "a.shadow"] {
        assert!(
            query(Action::Hover(at(negative))).items.is_empty(),
            "{negative}"
        );
    }
    let page = query(Action::Completion {
        position: at("b.put"),
        trigger: Some('.'),
    });
    assert!(
        matches!(&page.items[..],[Entry::Completion{type_name:Some(t),label,..}] if t=="fake.Long"&&label=="put(fake.Long)"),
        "{:?}",
        page.items
    );
    rt.apply(&[saved(
        API,
        "package store; class Box<T> { public T put(T x){return x;} }",
    )])
    .unwrap();
    assert!(query(Action::Hover(at("a.put"))).items.is_empty());
    rt.apply(&[saved(API,"package store; public class Box<T> { public java.lang.reflect.Method put(T x){return null;} }")]).unwrap();
    assert!(
        matches!(&query(Action::Completion{position:at("a.put"),trigger:Some('.')}).items[..],[Entry::Completion{type_name:Some(t),..}] if t=="java.lang.reflect.Method")
    );
}

#[test]
fn multiple_argument_diagnostics() {
    let src = "class Caller { Api a; void f(Long id){ a.save(id, \"😀,)\",\n id); } }";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[
        saved(USE, src),
        saved(
            API,
            "interface Api { void save(String a,String b,String c); }",
        ),
    ])
    .unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let ticket = |action| {
        e.query(
            "q",
            Some(Document {
                uri: USE.into(),
                version: 1,
            }),
            action,
            1,
        )
    };
    let first = e.run(ticket(Action::Diagnostics(Scope::File)), &c);
    let second = e.run(first.next.unwrap(), &c);
    assert!(second.next.is_none());
    let [Entry::Diagnostic { id: first_id, .. }] = &first.items[..] else {
        panic!()
    };
    let [Entry::Diagnostic { id, location, .. }] = &second.items[..] else {
        panic!()
    };
    assert_ne!(id, first_id);
    assert_eq!(location.range.start.line, 1);
    let fix = e.run(
        ticket(Action::CodeActions {
            diagnostic_id: id.clone(),
            range: location.range,
        }),
        &c,
    );
    let [Entry::CodeAction { edits, .. }] = &fix.items[..] else {
        panic!()
    };
    assert_eq!(
        apply_edits(src, edits).unwrap(),
        src.replace("\n id);", "\n java.lang.String.valueOf(id));")
    );
    for shadowed in [
        "interface Api<@A String> { void save(String a,String b,String c); }",
        "interface Api<String> { void save(String a,String b,String c); }",
        "interface Api { <String> void save(String a,String b,String c); }",
    ] {
        rt.apply(&[saved(API, shadowed)]).unwrap();
        let report = e.run(ticket(Action::Diagnostics(Scope::File)), &c);
        assert!(report.items.is_empty(), "{shadowed}: {:?}", report.items);
    }
}

#[test]
fn nested_dependency_members() {
    let src = "package app; import store.Box; import java.util.Map; class Caller { Box<Map<String, Long>> a; Box<Map<String, ?>> b; void f(){ a.get(); b.get(); } }";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let api = "file:///fixture/lib/src/main/java/store/Box.java";
    let caller = "file:///fixture/app/src/main/java/app/Caller.java";
    rt.apply(&[
        saved(caller,src),
        saved(api, "package store; public interface Box<T> { T get(); }"),
        saved("file:///fixture/lib/pom.xml","<project><groupId>g</groupId><artifactId>lib</artifactId></project>"),
        saved("file:///fixture/app/pom.xml","<project><groupId>g</groupId><artifactId>app</artifactId><dependencies><dependency><groupId>g</groupId><artifactId>lib</artifactId></dependency></dependencies></project>"),
    ]).unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let at = |needle: &str| position(src, src.find(needle).unwrap() + 2).unwrap();
    let query = |action| {
        e.run(
            e.query(
                "call",
                Some(Document {
                    uri: caller.into(),
                    version: 1,
                }),
                action,
                20,
            ),
            &Cancellation::default(),
        )
    };

    let complete = |receiver| {
        query(Action::Completion {
            position: at(receiver),
            trigger: Some('.'),
        })
    };
    let page = complete("a.get");
    assert!(
        matches!(&page.items[..],[Entry::Completion{type_name:Some(t),label,..}] if t=="java.util.Map<String,Long>" && label=="get()"),
        "{:?}",
        page.items
    );
    assert!(complete("b.get").items.is_empty());
    assert!(
        matches!(&query(Action::Hover(at("a.get"))).items[..],[Entry::Hover{source,..}] if source.document.uri==api)
    );
}

#[test]
fn inherited_receiver_members() {
    let src = "package app; import model.User; class Caller { User user; void f(Long id){ user.find(id); } }";
    let base = "file:///fixture/Base.java";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[
        saved(USE,src),
        saved(API,"package model; public class User extends Audit { public String find(String key){return key;} }"),
        saved("file:///fixture/Audit.java","package model; import repo.Base; public class Audit extends Base<Long> {}"),
        saved(base,"package repo; public class Base<T> { public T find(T key){return key;} public String find(String key){return key;} private T find(Integer i){return null;} }"),
        saved("file:///fixture/Other.java","package other; public class Base {public void find(Long id){} }")
    ]).unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let call = src.find("find(").unwrap();
    let at = |n| position(src, call + n).unwrap();
    let c = Cancellation::default();
    let query = |action| {
        e.run(
            e.query(
                "q",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                action,
                20,
            ),
            &c,
        )
    };
    let completion = query(Action::Completion {
        position: at(2),
        trigger: None,
    });
    let labels: Vec<_> = completion
        .items
        .iter()
        .filter_map(|entry| match entry {
            Entry::Completion {
                label, type_name, ..
            } => Some((label.as_str(), type_name.as_deref())),
            _ => None,
        })
        .collect();
    assert_eq!(
        labels,
        vec![
            ("find(String)", Some("String")),
            ("find(Long)", Some("Long"))
        ]
    );
    let first = || {
        e.run(
            e.query(
                "page",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                Action::Completion {
                    position: at(2),
                    trigger: None,
                },
                1,
            ),
            &c,
        )
    };
    let next = first().next.unwrap();
    let second = e.run(first().next.unwrap(), &c);
    assert!(matches!(&second.items[..],[Entry::Completion{label,..}] if label=="find(Long)"));
    assert!(second.next.is_none());
    let hover = query(Action::Hover(at(1)));
    assert!(
        matches!(&hover.items[..],[Entry::Hover{source,signature,..}] if source.document.uri==base && signature=="find(Long)"),
        "{:?}",
        hover.items
    );
    let hints = query(Action::SignatureHelp(at(5)));
    assert!(
        matches!(&hints.items[..],[Entry::SignatureHelp{signatures,active_signature,..}] if signatures.len()==2 && signatures[*active_signature]=="find(Long)")
    );
    rt.apply(&[Change::Edit {
        session: "S".into(),
        document: Document {
            uri: base.into(),
            version: 2,
        },
        text: "package repo; public class Base<T> { public T find(Integer key){return null;} }"
            .into(),
    }])
    .unwrap();
    assert_eq!(e.revalidate(&hover, &c), Err(Status::Stale));
    assert!(query(Action::Hover(at(1))).items.is_empty());
    assert!(query(Action::Diagnostics(Scope::File)).items.is_empty());
    assert_eq!(e.run(next, &c).status, Status::Stale);
    rt.apply(&[saved(API, "package model; class User extends Audit {}")])
        .unwrap();
    assert!(
        query(Action::Completion {
            position: at(2),
            trigger: None
        })
        .items
        .is_empty()
    );
}

#[test]
#[ignore = "requires authorized RuoYi snapshot"]
fn ruoyi_inherited_receiver_signature() {
    let root =
        std::path::Path::new("target/real/RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981");
    let read = |path: &str| std::fs::read_to_string(root.join(path)).unwrap();
    let caller =
        read("ruoyi-admin/src/main/java/com/ruoyi/web/controller/system/SysUserController.java");
    let user = read("ruoyi-common/src/main/java/com/ruoyi/common/core/domain/entity/SysUser.java");
    let base = read("ruoyi-common/src/main/java/com/ruoyi/common/core/domain/BaseEntity.java");
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[
        saved(USE, &caller),
        saved(API, &user),
        saved("file:///fixture/BaseEntity.java", &base),
    ])
    .unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let editor = Editor::new(&h, "S", &epoch, Some(&p));
    let mut lines = Vec::new();
    for name in ["setCreateBy", "setUpdateBy"] {
        for (offset, _) in caller.match_indices(&format!("user.{name}(")) {
            let pos = position(&caller, offset + 6 + name.len()).unwrap();
            lines.push(pos.line);
            let page = editor.run(
                editor.query(
                    "signature",
                    Some(Document {
                        uri: USE.into(),
                        version: 1,
                    }),
                    Action::SignatureHelp(pos),
                    20,
                ),
                &Cancellation::default(),
            );
            assert!(
                matches!(&page.items[..],[Entry::SignatureHelp{signatures,..}] if signatures==&[format!("{name}(String)")]),
                "{:?}",
                page.items
            );
        }
    }
    assert_eq!(lines, vec![140, 169, 199, 213]);
}

#[test]
fn intermediate_override_and_generic_delegation() {
    let src = "package model; class Caller { User user; Child<Long> child; void f(Id id, Long n){ user.find(id); child.find(n); } }";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(USE,src),
        saved(API,"package model; class User extends Audit {} class Id {} class Child<T> extends Mid<T> {} class Mid<U> extends Base<U> {}"),
        saved("file:///fixture/Audit.java","package model; class Audit extends Base<Id> { public Id find(Id id){return id;} }"),
        saved("file:///fixture/Base.java","package model; class Base<T> { public T find(T t){return t;} }")
    ]).unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let hover = |name: &str| {
        e.run(
            e.query(
                "q",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                Action::Hover(position(src, src.find(name).unwrap()).unwrap()),
                20,
            ),
            &Cancellation::default(),
        )
    };
    let page = hover("find(id)");
    assert!(!page.items.iter().any(|entry|matches!(entry,Entry::Hover{source,..} if source.document.uri.ends_with("/Base.java"))),"{:?}",page.items);
    let page = hover("find(n)");
    assert!(
        matches!(&page.items[..],[Entry::Hover{source,signature,..}] if source.document.uri.ends_with("/Base.java") && signature=="find(Long)"),
        "{:?}",
        page.items
    );
}

#[test]
fn generic_interface_defaults() {
    let src = "package app; import api.Repo; import api.Impl; class Caller { Repo r; Impl i; void f(Long id){ r.lookup(id); i.lookup(id); r.hidden(id); r.utility(id); } }";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    let root = "file:///fixture/Root.java";
    rt.apply(&[saved(USE,src),
        saved(API,"package api; public interface Repo extends Mid<Long> { String lookup(String key); }"),
        saved("file:///fixture/Impl.java","package api; public class Impl implements Repo { public String lookup(String key){return key;} }"),
        saved("file:///fixture/Mid.java","package api; public interface Mid<U> extends Root<U> {}"),
        saved(root,"package api; public interface Root<T> { default T lookup(T id){return id;} private void hidden(Long id){} static void utility(Long id){} }"),
        saved("file:///fixture/Fake.java","package fake; public interface Root<T> { default T lookup(T id){return id;} }")
    ]).unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let at = |name: &str, n: usize| position(src, src.find(name).unwrap() + n).unwrap();
    let c = Cancellation::default();
    let query = |action| {
        e.run(
            e.query(
                "q",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                action,
                20,
            ),
            &c,
        )
    };
    for receiver in ["r.lookup", "i.lookup"] {
        let hover = query(Action::Hover(at(receiver, 2)));
        assert!(
            matches!(&hover.items[..],[Entry::Hover{source,signature,..}] if source.document.uri==root && signature=="lookup(Long)"),
            "{:?}",
            hover.items
        );
    }
    let page = query(Action::Completion {
        position: at("r.lookup", 4),
        trigger: None,
    });
    assert!(
        matches!(&page.items[..],[Entry::Completion{label,..},Entry::Completion{label:second,type_name:Some(ty),..}] if label=="lookup(String)" && second=="lookup(Long)" && ty=="Long"),
        "{:?}",
        page.items
    );
    let page = query(Action::SignatureHelp(at("r.lookup", 9)));
    assert!(
        matches!(&page.items[..],[Entry::SignatureHelp{signatures,active_signature,..}] if signatures.len()==2 && signatures[*active_signature]=="lookup(Long)")
    );
    for name in ["r.hidden", "r.utility"] {
        assert!(query(Action::Hover(at(name, 2))).items.is_empty());
    }
    let old = query(Action::Hover(at("r.lookup", 2)));
    rt.apply(&[Change::Edit{session:"S".into(),document:Document{uri:API.into(),version:2},text:"package api; public interface Repo extends Mid<Long>, Other {} interface Other { Long lookup(Long n); }".into()}]).unwrap();
    assert_eq!(e.revalidate(&old, &c), Err(Status::Stale));
    assert!(query(Action::Hover(at("r.lookup", 2))).items.is_empty());
    rt.apply(&[Change::Edit{session:"S".into(),document:Document{uri:API.into(),version:3},text:"package api; public interface Repo extends Mid<Long> { default Long lookup(Long n){return n;} }".into()}]).unwrap();
    let hover = query(Action::Hover(at("r.lookup", 2)));
    assert!(
        matches!(&hover.items[..],[Entry::Hover{source,..}] if source.document.uri==API && source.document.version==3)
    );
    // A second path to a more specific interface must not select Root.
    let impl_uri = "file:///fixture/Impl.java";
    rt.apply(&[
        saved(impl_uri,"package api; public class Impl extends Parent implements MoreSpecific {}"),
        saved("file:///fixture/MoreSpecific.java","package api; public interface MoreSpecific extends Root<Long> { default Long lookup(Long id){return id;} }"),
        saved("file:///fixture/Parent.java","package api; public class Parent implements Root<Long> {}")
    ]).unwrap();
    assert!(query(Action::Hover(at("i.lookup", 2))).items.is_empty());
    rt.apply(&[saved("file:///fixture/Parent.java","package api; public class Parent implements Root<Long> { public Long lookup(Long id){return id;} }")]).unwrap();
    let actual = query(Action::Hover(at("i.lookup", 2)));
    assert!(
        matches!(&actual.items[..],[Entry::Hover{source,..}] if source.document.uri.ends_with("/Parent.java"))
    );
}

#[test]
#[ignore = "authorized mall caller and repository with a synthetic parent interface"]
fn mall_repository_missing_then_synthetic_parent() {
    let root = std::path::Path::new(
        "target/real/mall-dcaa93b3150352e5044708d7211b5bed0af4509f/mall-portal/src/main/java/com/macro/mall/portal",
    );
    let caller =
        std::fs::read_to_string(root.join("service/impl/MemberReadHistoryServiceImpl.java"))
            .unwrap();
    let repo =
        std::fs::read_to_string(root.join("repository/MemberReadHistoryRepository.java")).unwrap();
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[
        saved(USE, &caller),
        saved(API, &repo),
        saved(
            "file:///fixture/Fake.java",
            "package fake; public interface MongoRepository<T,ID>{ void deleteAll(T item); }",
        ),
    ])
    .unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let at = position(&caller, caller.find("deleteAll(deleteList)").unwrap() + 10).unwrap();
    assert_eq!(at.line, 68);
    let help = || {
        e.run(
            e.query(
                "q",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                Action::SignatureHelp(at),
                20,
            ),
            &Cancellation::default(),
        )
    };
    let missing = help();
    assert_eq!(missing.status, Status::Partial);
    assert!(missing.items.is_empty());
    rt.apply(&[saved("file:///fixture/Synthetic.java","package org.springframework.data.mongodb.repository; public interface MongoRepository<T,ID>{ void deleteAll(java.lang.Iterable<T> items); }")]).unwrap();
    let page = help();
    assert!(
        matches!(&page.items[..],[Entry::SignatureHelp{signatures,..}] if signatures==&["deleteAll(java.lang.Iterable<com.macro.mall.portal.domain.MemberReadHistory>)"]),
        "{:?}",
        page.items
    );
}

#[test]
fn generic_argument_across_files() {
    let src = "package app; import lib.Box; class Caller { Box<String> text; Box<Long> ids; void f(Long id){ text.put(id); ids.put(id); text.ids().put(id); } }";
    let api = "package lib; public interface Box<T> { Box<Long> ids(); void put(T value); }";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(USE, src), saved(API, api)]).unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let run = |action| {
        e.run(
            e.query(
                "q",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                action,
                20,
            ),
            &c,
        )
    };
    let report = || run(Action::Diagnostics(Scope::File));
    let page = report();
    assert_eq!(page.status, Status::Partial);
    let [
        Entry::Diagnostic {
            id,
            location,
            related,
            message,
            ..
        },
    ] = &page.items[..]
    else {
        panic!("{:?}", page.items)
    };
    assert_eq!(message, "Expected String, received Long");
    assert_eq!(related[0].document.uri, API);
    let fixes = run(Action::CodeActions {
        diagnostic_id: id.clone(),
        range: location.range,
    });
    let [Entry::CodeAction { edits, .. }] = &fixes.items[..] else {
        panic!("{:?}", fixes.items)
    };
    assert_eq!(
        apply_edits(src, edits).unwrap(),
        src.replace("text.put(id)", "text.put(java.lang.String.valueOf(id))")
    );
    rt.apply(&[Change::Edit {
        session: "S".into(),
        document: Document {
            uri: API.into(),
            version: 2,
        },
        text: "package lib; public interface Box<T> { void put(Long value); }".into(),
    }])
    .unwrap();
    assert_eq!(e.revalidate(&fixes, &c), Err(Status::Stale));
    assert!(report().items.is_empty());
    rt.apply(&[Change::Close {
        session: "S".into(),
        uri: API.into(),
    }])
    .unwrap();
    assert_eq!(report().items.len(), 1);
    for alternate in [
        "package lib; public interface Box<T> { void put(T v); void put(Long v); }",
        "package lib; public interface Box<T> { <T> void put(T v); }",
        "package lib; public interface Box<T> extends Parent { void put(T v); }",
        "package lib; public interface Box<T extends Number> { void put(T v); }",
        "package lib; interface Box<T> { void put(T v); }",
        "package lib; public class Box<T> { private void put(T v){} }",
    ] {
        rt.apply(&[saved(API, alternate)]).unwrap();
        let page = report();
        assert!(page.items.is_empty(), "{alternate} {:?}", page.items);
    }
    rt.apply(&[
        saved(API, api),
        saved("file:///fixture/duplicate.java", api),
    ])
    .unwrap();
    assert!(report().items.is_empty());
}

#[test]
fn package_types_are_not_java_lang_scalars() {
    let src = "package app; import lib.Api; class Caller { Api<String> text; Api<java.lang.String> explicit; Api<Integer> ids; void f(Long id, java.lang.Long num){ text.put(id); explicit.put(num); ids.put(\"x\"); } }";
    let api = "package lib; public interface Api<T> { void put(T value); }";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(USE, src), saved(API, api)]).unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let run = |action| {
        e.run(
            e.query(
                "q",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                action,
                20,
            ),
            &c,
        )
    };
    let report = || run(Action::Diagnostics(Scope::File));

    let sibling = "file:///fixture/Types.java";
    rt.apply(&[saved(
        sibling,
        "package other; class String {} class Long extends String {}",
    )])
    .unwrap();
    assert_eq!(report().items.len(), 3);
    rt.apply(&[Change::Edit {
        session: "S".into(),
        document: Document {
            uri: sibling.into(),
            version: 2,
        },
        text: "package app; class String {} class Long extends String {}".into(),
    }])
    .unwrap();
    let page = report();
    assert_eq!(page.status, Status::Partial);
    assert!(
        matches!(&page.items[..], [Entry::Diagnostic {location, ..}, Entry::Diagnostic {location: literal, message, ..}] if location.range.start == position(src,src.find("put(num)").unwrap()).unwrap() && literal.range.start == position(src,src.rfind("put").unwrap()).unwrap() && message == "Expected Integer, received String"),
        "legal widening conversion: {:?}",
        page.items
    );
    rt.apply(&[Change::Close {
        session: "S".into(),
        uri: sibling.into(),
    }])
    .unwrap();
    assert_eq!(report().items.len(), 3);
}

const BASE: &str = "file:///fixture/BaseController.java";
fn base_controller() -> String {
    std::fs::read_to_string("target/real/RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981/ruoyi-common/src/main/java/com/ruoyi/common/core/controller/BaseController.java").unwrap()
}

fn user_sources() -> (String, String) {
    let root =
        std::path::Path::new("target/real/RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981");
    let api = std::fs::read_to_string(
        root.join("ruoyi-system/src/main/java/com/ruoyi/system/service/ISysUserService.java"),
    )
    .unwrap();
    let caller =
        std::fs::read_to_string(root.join(
            "ruoyi-admin/src/main/java/com/ruoyi/web/controller/system/SysUserController.java",
        ))
        .unwrap();
    (api, caller)
}

#[test]
fn service_journey_public() {
    service_journey(
        "interface Users { Object selectUserById(Long userId); }",
        "class Controller { Users users; void read(Long userId) {\n users.selectUserById(userId);\n users.selectUserById(userId); } }",
        0,
        [1, 2],
        None,
        Some((
            "class Profile { Users users; void go() { Long userId = 1L; users.selectUserById(userId); } }",
            0,
        )),
    );
}

#[test]
#[ignore = "requires authorized local RuoYi source"]
fn service_journey_ruoyi() {
    let (api, caller) = user_sources();
    service_journey(
        &api,
        &caller,
        51,
        [107, 225],
        Some(&base_controller()),
        None,
    );
}

#[test]
#[ignore = "requires authorized local RuoYi source"]
fn ruoyi_both_controllers() {
    let (api, caller) = user_sources();
    let profile=std::fs::read_to_string("target/real/RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981/ruoyi-admin/src/main/java/com/ruoyi/web/controller/system/SysProfileController.java").unwrap();
    service_journey(
        &api,
        &caller,
        51,
        [107, 225],
        Some(&base_controller()),
        Some((&profile, 98)),
    );
}

fn service_journey(
    api: &str,
    caller: &str,
    declaration: u32,
    lines: [u32; 2],
    base: Option<&str>,
    profile: Option<(&str, u32)>,
) {
    const PROFILE: &str = "file:///fixture/Profile.java";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(API, api), saved(USE, caller)]).unwrap();
    if let Some(base) = base {
        rt.apply(&[saved(BASE, base)]).unwrap();
    }
    if let Some((text, _)) = profile {
        rt.apply(&[saved(PROFILE, text)]).unwrap();
    }
    let open = |session: &str| {
        let p = facts.provider(rt.session(session).unwrap());
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        (p, h)
    };
    let (pa, ha) = open("A");
    let (pb, hb) = open("B");
    let (ea, eb) = (|| ha.revision(), || hb.revision());
    let a = Editor::new(&ha, "A", &ea, Some(&pa));
    let b = Editor::new(&hb, "B", &eb, Some(&pb));
    let c = Cancellation::default();
    let doc = |uri: &str, version| Document {
        uri: uri.into(),
        version,
    };
    let edit = |uri: &str, version, text: &str| Change::Edit {
        session: "A".into(),
        document: doc(uri, version),
        text: text.into(),
    };
    let at = caller.find("selectUserById(userId)").unwrap();
    let pos = position(caller, at).unwrap();
    assert_eq!(pos.line, lines[0]);
    let req=serde_json::from_value(serde_json::json!({
        "contract":"H1","operation":"definition","workspaceId":"W","sessionId":"A","revision":ha.revision(),
        "requestId":"navigate","document":{"uri":USE,"version":1},"position":pos
    })).unwrap();
    let page = collect(&pa, &ha, &req, &c);
    assert_eq!(page.items.len(), 1, "{page:?}");
    assert_eq!(page.items[0].uri, API);
    assert_eq!(page.status, Status::Ok);
    assert!(page.complete);
    assert_eq!(page.items[0].confidence, Confidence::Exact);
    let name = "selectUserById";
    let offset = api.find("selectUserById(Long userId)").unwrap();
    assert_eq!(page.items[0].range.start.line, declaration);
    assert_eq!(page.items[0].range.start, position(api, offset).unwrap());
    assert_eq!(
        page.items[0].range.end,
        position(api, offset + name.len()).unwrap()
    );
    assert!(page.next_cursor.is_none());
    let query = |action| a.run(a.query("file", Some(doc(USE, 1)), action, 20), &c);
    let diagnostics = || {
        a.run(
            a.query("project", None, Action::Diagnostics(Scope::Project), 1),
            &c,
        )
    };
    let other = || {
        b.run(
            b.query("other", None, Action::Diagnostics(Scope::Project), 1),
            &c,
        )
    };
    let sig = || Action::SignatureHelp(position(caller, at + "selectUserById(".len()).unwrap());
    let old = query(sig());
    assert!(
        matches!(&old.items[..],[Entry::SignatureHelp{signatures,..}] if signatures==&["selectUserById(Long)"])
    );
    let baseline = diagnostics();
    assert_eq!(baseline.status, Status::Partial);
    assert!(baseline.items.is_empty());
    let draft = api.replace(
        "selectUserById(Long userId)",
        "selectUserById(String userId)",
    );
    rt.apply(&[edit(API, 2, &draft)]).unwrap();
    assert_eq!(a.revalidate(&old, &c), Err(Status::Stale));
    assert!(
        matches!(&query(sig()).items[..],[Entry::SignatureHelp{signatures,..}] if signatures==&["selectUserById(String)"])
    );
    let unchanged = b.run(b.query("signature", Some(doc(USE, 1)), sig(), 20), &c);
    assert!(
        matches!(&unchanged.items[..],[Entry::SignatureHelp{signatures,..}] if signatures==&["selectUserById(Long)"])
    );
    let members = query(Action::Completion {
        position: position(caller, at + "selectUserByI".len()).unwrap(),
        trigger: None,
    });
    assert!(
        matches!(&members.items[..],[Entry::Completion{label,..}] if label=="selectUserById(String)"),
        "{:?}",
        members.items
    );
    let check = |remaining: &[u32]| {
        let mut expected = remaining
            .iter()
            .map(|&line| (USE, line))
            .collect::<Vec<_>>();
        if !remaining.is_empty()
            && let Some((_, line)) = profile
        {
            expected.push((PROFILE, line));
        }
        let mut page = diagnostics();
        assert_eq!(page.status, Status::Partial);
        let mut items = page.items.clone();
        let mut next = page.next.take();
        while let Some(q) = next {
            assert!(items.len() < expected.len());
            let more = a.run(q, &c);
            assert_eq!(more.status, Status::Partial);
            assert_eq!(more.items.len(), 1);
            items.extend(more.items);
            next = more.next;
        }
        let got = items
            .iter()
            .map(|item| match item {
                Entry::Diagnostic {
                    location,
                    rule,
                    related,
                    ..
                } if rule == "java.argument.type" => {
                    assert_eq!(related[0].document, doc(API, 2));
                    assert_eq!(related[0].range.start.line, declaration);
                    (location.document.uri.as_str(), location.range.start.line)
                }
                _ => panic!("unexpected {item:?}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(got, expected);
        let clean = other();
        assert_eq!(clean.status, Status::Partial);
        assert!(clean.items.is_empty() && clean.next.is_none());
        page
    };
    let stale_next = diagnostics().next.unwrap();
    let errors = check(&lines);
    let Entry::Diagnostic { id, location, .. } = &errors.items[0] else {
        unreachable!()
    };
    let fixes = query(Action::CodeActions {
        diagnostic_id: id.clone(),
        range: location.range,
    });
    let [Entry::CodeAction { edits, .. }] = &fixes.items[..] else {
        panic!("missing fix")
    };
    let fixed = apply_edits(caller, edits).unwrap();
    assert_eq!(
        fixed,
        caller.replacen(
            "selectUserById(userId)",
            "selectUserById(java.lang.String.valueOf(userId))",
            1
        )
    );
    rt.apply(&[edit(USE, 2, &fixed)]).unwrap();
    assert_eq!(a.revalidate(&fixes, &c), Err(Status::Stale));
    assert_eq!(a.run(stale_next, &c).status, Status::Stale);
    check(&lines[1..]);
    // Replay the original text as a new version, without touching the source tree.
    rt.apply(&[edit(USE, 3, caller)]).unwrap();
    check(&lines);
    rt.apply(&[Change::Close {
        session: "A".into(),
        uri: API.into(),
    }])
    .unwrap();
    check(&[]);
}

fn choose_type(caller: &str, api: &str, prefix: &str, name: &str) -> String {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(USE, caller), saved(API, api)]).unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let at = caller.rfind(prefix).unwrap() + prefix.len();
    let page = e.run(
        e.query(
            "types",
            Some(Document {
                uri: USE.into(),
                version: 1,
            }),
            Action::Completion {
                position: position(caller, at).unwrap(),
                trigger: None,
            },
            20,
        ),
        &Cancellation::default(),
    );
    assert_eq!(page.status, Status::Partial);
    let [
        Entry::Completion {
            qualified_name,
            replace,
            imports,
            ..
        },
    ] = &page.items[..]
    else {
        panic!("expected one type: {:?}", page.items)
    };
    assert_eq!(qualified_name, name);
    let mut edits = imports.clone();
    edits.push(replace.clone());
    apply_edits(caller, &edits).unwrap()
}

#[test]
fn import_keeps_existing_simple_type_bindings() {
    let api = "package custom; public class String {}";
    let src = "package app; class Caller { String original; Str next; }";
    assert_eq!(
        choose_type(src, api, "Str", "custom.String"),
        src.replace("Str next", "custom.String next")
    );
    for (caller, short, full) in [
        (
            "package app; class Caller { Object x = String.valueOf(1); Str next; }",
            "Str",
            "custom.String",
        ),
        (
            "package app; class Caller { @Override public String toString(){return null;} Ove next; }",
            "Ove",
            "custom.Override",
        ),
    ] {
        let decl = format!(
            "package custom; public class {} {{}}",
            full.rsplit('.').next().unwrap()
        );
        assert_eq!(
            choose_type(caller, &decl, short, full),
            caller.replace(&format!("{short} next"), &format!("{full} next"))
        );
    }
    let imported = "package app; import custom.String; class Caller { String original; Str next; }";
    assert_eq!(
        choose_type(imported, api, "Str", "custom.String"),
        imported.replace("Str next", "String next")
    );
    let qualified = "package app;\nclass Caller { java.lang.String original; Str next; }";
    assert_eq!(
        choose_type(qualified, api, "Str", "custom.String"),
        "package app;\nimport custom.String;\nclass Caller { java.lang.String original; String next; }"
    );
}

#[test]
#[ignore = "requires authorized RuoYi snapshot"]
fn ruoyi_restore_service_import() {
    let (api, caller) = user_sources();
    let name = "com.ruoyi.system.service.ISysUserService";
    let nl = if caller.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let draft = caller
        .replace(&format!("import {name};{nl}"), "")
        .replace("ISysUserService userService", "ISysUs userService");
    assert_ne!(draft, caller);
    assert_eq!(choose_type(&draft, &api, "ISysUs", name), caller);
}

fn return_type_target(caller: &str, api: &str, line: usize, needle: &str) -> hyper_lsp_core::Page {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[
        saved(USE, caller),
        saved(API, api),
        saved(
            "file:///fixture/Other.java",
            "package other; public class CommonResult<T> {}",
        ),
    ])
    .unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let row = caller.lines().nth(line).unwrap();
    let col = row[..row.find(needle).unwrap()].encode_utf16().count();
    let req=serde_json::from_value(serde_json::json!({
        "contract":"H1","operation":"typeDefinition","workspaceId":"W","sessionId":"S","revision":h.revision(),
        "requestId":"type","document":{"uri":USE,"version":1},"position":{"line":line,"character":col}
    })).unwrap();
    collect(&p, &h, &req, &Cancellation::default())
}

#[test]
fn parameterized_type_definition_uses_declared_owner() {
    let caller = "package app; import lib.CommonResult; class C { CommonResult<Page<Item>> find(){ return null; } CommonResult<Item> result; }";
    for needle in ["find(", "result;"] {
        let page = return_type_target(
            caller,
            "package lib; public class CommonResult<T> {}",
            0,
            needle,
        );
        assert_eq!(page.status, Status::Ok, "{page:?}");
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].uri, API);
        assert_eq!(page.items[0].confidence, Confidence::Exact);
        let missing = return_type_target(caller, "package lib; public class Item {}", 0, needle);
        assert!(missing.items.is_empty());
        assert_eq!(missing.status, Status::Partial);
    }
}

#[test]
#[ignore = "requires authorized mall snapshot"]
fn mall_brand_generic_return_type() {
    let root = std::path::Path::new("target/real/mall-dcaa93b3150352e5044708d7211b5bed0af4509f");
    let caller = std::fs::read_to_string(
        root.join("mall-admin/src/main/java/com/macro/mall/controller/PmsBrandController.java"),
    )
    .unwrap();
    let api = std::fs::read_to_string(
        root.join("mall-common/src/main/java/com/macro/mall/common/api/CommonResult.java"),
    )
    .unwrap();
    for (line, needle) in [(30, "getList("), (78, "getList("), (89, "getItem(")] {
        let page = return_type_target(&caller, &api, line, needle);
        assert!(page.complete && page.next_cursor.is_none(), "{page:?}");
        assert_eq!(page.status, Status::Ok);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].uri, API);
        assert_eq!(page.items[0].confidence, Confidence::Exact);
        assert_eq!(
            page.items[0].range.start,
            Position {
                line: 6,
                character: 13
            }
        );
        assert_eq!(
            page.items[0].range.end,
            Position {
                line: 6,
                character: 25
            }
        );
    }
}

#[test]
fn nested_type_blocks_a_competing_generic_import() {
    let caller = "package app; import lib.CommonResult; class C { static class CommonResult<T> {} CommonResult<String> result; }";
    let page = return_type_target(
        caller,
        "package lib; public class CommonResult<T> {}",
        0,
        "result;",
    );
    assert!(page.items.is_empty(), "{page:?}");
    assert_eq!(page.status, Status::Partial);
}

#[test]
fn explicit_generic_owner_survives_nested_namesake() {
    let caller = "package app; import lib.CommonResult; class C<T extends Number> { static class CommonResult<X> {} lib.CommonResult<T> value; lib.CommonResult<Page<T>> find(){ return null; } CommonResult<lib.CommonResult<T>> local; }";
    let api = "package lib; public class CommonResult<T> {}";
    for token in ["value;", "find("] {
        let page = return_type_target(caller, api, 0, token);
        assert_eq!(page.status, Status::Ok, "{page:?}");
        assert!(page.complete && page.next_cursor.is_none());
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].uri, API);
        assert_eq!(page.items[0].confidence, Confidence::Exact);
    }
    let local = return_type_target(caller, api, 0, "local;");
    assert_eq!(local.status, Status::Partial);
    assert!(local.items.is_empty());
}

#[test]
fn shadowed_package_head_cannot_prove_generic_owner() {
    let caller = "class C { static class lib {} lib.CommonResult<String> value; }";
    let page = return_type_target(
        caller,
        "package lib; public class CommonResult<T> {}",
        0,
        "value;",
    );
    assert_eq!(page.status, Status::Partial);
    assert!(page.items.is_empty());
}

#[test]
fn imported_package_head_cannot_prove_generic_owner() {
    for caller in [
        "import other.lib; class C { static class CommonResult<T> {} lib.CommonResult<String> value; }",
        "import other.lib; class C { lib.CommonResult<String> value; }",
        "import static other.Types.lib; class C { lib.CommonResult<String> value; }",
        "class C<lib> { lib.CommonResult<String> value; }",
    ] {
        let page = return_type_target(
            caller,
            "package lib; public class CommonResult<T> {}",
            0,
            "value;",
        );
        assert!(page.items.is_empty(), "{caller} {page:?}");
        assert_eq!(page.status, Status::Partial);
    }
}

#[test]
fn enum_members_after_constants_keep_one_indent_and_valid_selections() {
    let src = "enum Mode {\r\nON, OFF\r\n;\r\n/* \u{1f600} {\r\n  keep } */\r\n  String label = \"\u{1f600}}\";\r\nString text() {\r\nreturn label; // }\r\n}\r\n}\r\n";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(USE, src)]).unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let request = |version, selection| {
        e.query(
            "fmt",
            Some(Document {
                uri: USE.into(),
                version,
            }),
            Action::Format {
                selection,
                style: "default".into(),
                newline: "\r\n".into(),
            },
            20,
        )
    };
    let ticket = |selection| request(1, selection);
    let whole = e.run(ticket(None), &c);
    assert_eq!(whole.status, Status::Partial);
    let [Entry::Format { edits, .. }] = &whole.items[..] else {
        panic!()
    };
    assert_eq!(
        apply_edits(src, edits).unwrap(),
        "enum Mode {\r\n    ON, OFF\r\n    ;\r\n    /* \u{1f600} {\r\n  keep } */\r\n    String label = \"\u{1f600}}\";\r\n    String text() {\r\n        return label; // }\r\n    }\r\n}\r\n"
    );
    let select = |start, end| {
        Some(Range {
            start: Position {
                line: 5,
                character: start,
            },
            end: Position {
                line: 5,
                character: end,
            },
        })
    };
    let selected = e.run(ticket(select(0, 20)), &c);
    let [Entry::Format { edits, .. }] = &selected.items[..] else {
        panic!()
    };
    assert_eq!(
        apply_edits(src, edits).unwrap(),
        src.replace("  String label", "    String label")
    );
    assert!(e.run(ticket(select(1, 20)), &c).items.is_empty());
    assert_eq!(e.run(ticket(select(0, 19)), &c).status, Status::Error);
    let cancelled = Cancellation::default();
    cancelled.cancel();
    assert_eq!(e.run(ticket(None), &cancelled).status, Status::Cancelled);
    rt.apply(&[Change::Edit {
        session: "S".into(),
        document: Document {
            uri: USE.into(),
            version: 2,
        },
        text: src.replace("OFF", "IDLE").into(),
    }])
    .unwrap();
    assert_eq!(e.revalidate(&selected, &c), Err(Status::Stale));
    assert_eq!(e.run(ticket(None), &c).status, Status::Stale);
    assert!(!e.run(request(2, None), &c).items.is_empty());
    rt.revoke();
    let denied = e.run(request(2, None), &c);
    assert_eq!(denied.status, Status::Stale);
    assert!(denied.items.is_empty());
}

#[test]
fn string_fix_respects_shadowed_java_and_utf16_ranges() {
    let src = concat!(
        "class Caller { Api api;\r\n",
        "void blocked(Long id, Object java) { api.run(id); }\r\n",
        "void local(Long id) { Object java = null; api.run(id); }\r\n",
        "void nested(Long id) { java.util.function.Consumer<Object> f = java -> api.run(id); }\r\n",
        "void loop(Long id, Object[] xs) { for (Object java : xs) api.run(id); }\r\n",
        "void pattern(Long id, Object o) { if(o instanceof String java) api.run(id); }\r\n",
        "void resource(Long id) throws Exception { try (AutoCloseable java = null) { api.run(id); }\r\n",
        "finally { /* safe */ api.run(id); } }\r\n",
        "void ok(Long id) { String s = \"\u{1f600} java\"; /* java */ api.run(id); }\r\n",
        "}"
    );
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[
        saved(USE, src),
        saved(API, "interface Api {void run(String id);}"),
    ])
    .unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let query = |action| {
        e.run(
            e.query(
                "check",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                action,
                20,
            ),
            &c,
        )
    };
    let report = query(Action::Diagnostics(Scope::File));
    assert_eq!(report.items.len(), 8);
    for item in report.items {
        let Entry::Diagnostic {
            id,
            location,
            fix_ids,
            ..
        } = item
        else {
            panic!()
        };
        let fix = query(Action::CodeActions {
            diagnostic_id: id,
            range: location.range,
        });
        assert_eq!(fix.status, Status::Partial);
        if location.range.start.line < 7 {
            assert!(
                fix_ids.is_empty() && fix.items.is_empty(),
                "unsafe fix on line {}",
                location.range.start.line
            );
        } else {
            let [Entry::CodeAction { id, edits, .. }] = &fix.items[..] else {
                panic!()
            };
            assert_eq!(&fix_ids, std::slice::from_ref(id));
            assert_eq!(
                apply_edits(src, edits).unwrap(),
                if location.range.start.line == 7 {
                    src.replace(
                        "/* safe */ api.run(id)",
                        "/* safe */ api.run(java.lang.String.valueOf(id))",
                    )
                } else {
                    src.replace(
                        "/* java */ api.run(id)",
                        "/* java */ api.run(java.lang.String.valueOf(id))",
                    )
                }
            );
        }
    }

    for caller in [
        "class Caller { static class java {} Api api; void f(Long id){api.run(id);} }",
        "class Caller { Api api; <java> void f(Long id){api.run(id);} }",
        "import static lib.Constants.java; class Caller { Api api; void f(Long id){api.run(id);} }",
    ] {
        rt.apply(&[
            saved(USE, caller),
            saved(
                "file:///fixture/Constants.java",
                "package lib; public class Constants { public static Object java; }",
            ),
        ])
        .unwrap();
        let report = query(Action::Diagnostics(Scope::File));
        assert!(
            matches!(&report.items[..],[Entry::Diagnostic{fix_ids,..}] if fix_ids.is_empty()),
            "{caller}: {:?}",
            report.items
        );
    }
}

#[test]
fn chained_generic_receiver_does_not_offer_factory_overloads() {
    let src = "package app; import facade.Gateway; class Caller { Gateway g;\r\n void f(Long id){ /* \u{1f600} */ g.box().find(id); } }";
    let gateway = "package facade; import repo.Box; public class Gateway { public Box<Long> box(){return null;} public void find(Long id){} public void finish(){} }";
    let target = "file:///fixture/Box.java";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[
        saved(USE, src),
        saved(API, gateway),
        saved(
            target,
            "package repo; public interface Box<T> { String find(String s); T find(T id); }",
        ),
        saved(
            "file:///fixture/Other.java",
            "package fake; public interface Box<T> { T find(T id); }",
        ),
    ])
    .unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let at = |delta| position(src, src.find("find").unwrap() + delta).unwrap();
    let request = |action| {
        e.query(
            "chain",
            Some(Document {
                uri: USE.into(),
                version: 1,
            }),
            action,
            1,
        )
    };
    let c = Cancellation::default();
    let hover = || e.run(request(Action::Hover(at(1))), &c);
    let help = || e.run(request(Action::SignatureHelp(at(5))), &c);
    let complete = || {
        e.run(
            request(Action::Completion {
                position: at(2),
                trigger: None,
            }),
            &c,
        )
    };
    let old = hover();
    assert!(
        matches!(&old.items[..],[Entry::Hover{source,signature,..}] if source.document.uri==target && signature=="find(Long)"),
        "{:?}",
        old.items
    );
    assert!(
        matches!(&help().items[..],[Entry::SignatureHelp{signatures,active_signature,active_parameter:Some(0)}] if signatures==&["find(String)","find(Long)"] && *active_signature==1)
    );
    let first = complete();
    assert!(
        matches!(&first.items[..],[Entry::Completion{label,replace,..}] if label=="find(String)" && replace.range.start==at(0) && replace.range.end==at(4))
    );
    let last = e.run(first.next.unwrap(), &c);
    assert!(matches!(&last.items[..],[Entry::Completion{label,..}] if label=="find(Long)"));
    assert!(last.next.is_none());
    let cancelled = Cancellation::default();
    cancelled.cancel();
    assert_eq!(
        e.run(complete().next.unwrap(), &cancelled).status,
        Status::Cancelled
    );
    let next = complete().next.unwrap();
    rt.apply(&[Change::Edit {
        session: "S".into(),
        document: Document {
            uri: API.into(),
            version: 2,
        },
        text: gateway.replace("Box<Long>", "Missing").into(),
    }])
    .unwrap();
    assert_eq!(e.revalidate(&old, &c), Err(Status::Stale));
    assert_eq!(e.run(next, &c).status, Status::Stale);
    for page in [hover(), help(), complete()] {
        assert_eq!(page.status, Status::Partial);
        assert!(page.items.is_empty());
    }

    let edit = |uri: &str, version, text: String| Change::Edit {
        session: "S".into(),
        document: Document {
            uri: uri.into(),
            version,
        },
        text: text.into(),
    };
    rt.apply(&[
        edit(API,3,gateway.replace("Box<Long> box()", "Box box() []")),
        edit(target,2,"package repo; public class Box { private void find(Long x){} public void find(Object x){} }".into())
    ]).unwrap();
    for page in [hover(), help(), complete()] {
        assert_eq!(page.status, Status::Partial);
        assert!(
            page.items.is_empty(),
            "array is not its element: {:?}",
            page.items
        );
    }
    rt.apply(&[edit(API, 4, gateway.replace("Box<Long>", "Box"))])
        .unwrap();
    assert!(hover().items.is_empty());
    assert!(
        matches!(&help().items[..],[Entry::SignatureHelp{signatures,..}] if signatures==&["find(Object)"])
    );
    let public = complete();
    assert!(matches!(&public.items[..],[Entry::Completion{label,..}] if label=="find(Object)"));
    assert!(public.next.is_none());
}

#[test]
fn inherited_java_binding_blocks_only_unsafe_conversions() {
    let src = concat!(
        "class Caller extends Mid { Api api; void f(Long id){api.run(id);} }\n",
        "class Safe extends Clean { Api api; void f(Long id){api.run(id);} }\n",
        "class Missing extends External { Api api; void f(Long id){api.run(id);} }\n",
        "class Impl implements Flags { Api api; void f(Long id){api.run(id);} }",
    );
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[
        saved(USE, src),
        saved("file:///fixture/Parents.java","class Mid extends Parent {} class Parent { protected Object java; } interface Flags { Object java = null; } class Clean {}"),
        saved(API, "interface Api {void run(String id);}"),
    ])
    .unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let query = |action| {
        e.run(
            e.query(
                "check",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                action,
                20,
            ),
            &c,
        )
    };
    let report = query(Action::Diagnostics(Scope::File));

    assert_eq!(report.items.len(), 4);
    for item in report.items {
        let Entry::Diagnostic {
            id,
            location,
            fix_ids,
            ..
        } = item
        else {
            panic!()
        };
        let fix = query(Action::CodeActions {
            diagnostic_id: id,
            range: location.range,
        });
        let line = location.range.start.line;
        let expected = usize::from(line == 1);
        assert_eq!(
            (fix_ids.len(), fix.items.len()),
            (expected, expected),
            "line {line}"
        );
    }

    rt.apply(&[
        saved(
            USE,
            "import static lib.Flags.*; class Caller { Api api; void f(Long id){api.run(id);} }",
        ),
        saved(
            "file:///fixture/Flags.java",
            "package lib; public interface Flags { Object java = null; }",
        ),
    ])
    .unwrap();
    let report = query(Action::Diagnostics(Scope::File));
    assert!(
        matches!(&report.items[..],[Entry::Diagnostic{fix_ids,..}] if fix_ids.is_empty()),
        "{:?}",
        report.items
    );

    rt.apply(&[saved(
        USE,
        "import java.util.*; class Caller { Api api; void f(Long id){api.run(id);} }",
    )])
    .unwrap();
    let report = query(Action::Diagnostics(Scope::File));
    assert!(
        matches!(&report.items[..],[Entry::Diagnostic{fix_ids,..}] if fix_ids.len()==1),
        "{:?}",
        report.items
    );
}

#[test]
fn format_cannot_spend_the_shared_attachment_twice() {
    let budget = Arc::new(Budget::new(100_000_000));
    let rt = Runtime::new("W", "file:///fixture/", budget.clone()).unwrap();
    let src = format!(
        "class Caller {{\n{} }}",
        (0..1000)
            .map(|i| format!("void f{i}() {{}}\n"))
            .collect::<String>()
    );
    let src = src.as_str();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(USE, src)]).unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let format = |selection, style: &str| {
        e.run(
            e.query(
                "fmt",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                Action::Format {
                    selection,
                    style: style.into(),
                    newline: "\r\n".into(),
                },
                20,
            ),
            &c,
        )
    };

    let held = budget
        .reserve(100_000_000 - budget.in_use() - 1_100_000)
        .unwrap();
    let base = budget.in_use();
    assert_eq!(format(None, "default").status, Status::BudgetExceeded);
    assert_eq!(budget.in_use(), base);
    drop(held);
    let base = budget.in_use();
    assert!(
        matches!(&format(None,"default").items[..],[Entry::Format{edits,..}] if edits.len()==1001 && edits[1000].range.start.line==1001 && edits[1000].expected==" ")
    );
    assert_eq!(budget.in_use(), base);
    c.cancel();
    assert_eq!(format(None, "default").status, Status::Cancelled);
    assert_eq!(budget.in_use(), base);
}

#[test]
fn cached_unit_does_not_authorize_unbudgeted_import_tree() {
    let budget = Arc::new(Budget::new(100_000_000));
    let rt = Runtime::new("W", "file:///fixture/", budget.clone()).unwrap();
    let facts = JavaFacts::install(&rt, 1_000_000).unwrap();
    let src = format!(
        "package demo; class Caller {{ Arr names; void f() {{ {} }} }}",
        "a++;".repeat(2500)
    );
    let src = src.as_str();
    rt.apply(&[
        saved(USE, src),
        saved(
            "file:///fixture/a/ArrayList.java",
            "package a; public class ArrayList {}",
        ),
    ])
    .unwrap();
    let session = rt.session("S").unwrap();
    let p = facts.provider(session.clone());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let run = || {
        e.run(
            e.query(
                "types",
                Some(Document {
                    uri: USE.into(),
                    version: 1,
                }),
                Action::Completion {
                    position: position(src, src.find(" names").unwrap()).unwrap(),
                    trigger: None,
                },
                1,
            ),
            &c,
        )
    };
    assert_eq!(run().items.len(), 1);
    // Keep both inputs active like a concurrent reader. Otherwise Core
    // legitimately reclaims idle Units while trying to grant parser work.
    let parses = facts.parses();
    let _active = [USE, "file:///fixture/a/ArrayList.java"].map(|uri| {
        session
            .facts(&session.view(facts.analysis(), uri).unwrap(), &c)
            .unwrap()
    });
    assert_eq!(facts.parses(), parses);
    let held = budget
        .reserve(100_000_000 - budget.in_use() - 1_100_000)
        .unwrap();
    let base = budget.in_use();
    assert_eq!(run().status, Status::BudgetExceeded);
    assert_eq!(budget.in_use(), base);
    drop(held);
    assert_eq!(run().items.len(), 1);
    assert_eq!(facts.parses(), parses);
}
