use hyper_java_lsp::create_provider;
use serde_json::{Value, json};
fn query(docs: &Value, path: &str, needle: &str) -> Value {
    let src = docs[path].as_str().unwrap();
    let prefix = &src[..src.find(needle).unwrap()];
    let p = create_provider("W", 1, "file:///src/", docs).unwrap();
    p.query(&json!({"contract":"H1","operation":"definition","workspaceId":"W","sessionId":"S","revision":1,"requestId":"1","document":{"uri":format!("file:///src/{path}"),"version":1},"position":{"line":prefix.matches('\n').count(),"character":prefix.rsplit('\n').next().unwrap().encode_utf16().count()}}))
}
fn check(docs: &Value, path: &str, needle: &str, file: &str, line: usize) {
    let a = query(docs, path, needle);
    assert_eq!(a["status"], "ok", "{a}");
    assert_eq!(a["items"].as_array().unwrap().len(), 1, "{a}");
    let i = &a["items"][0];
    assert_eq!(i["confidence"], "exact");
    assert_eq!(i["uri"], format!("file:///src/{file}"));
    assert_eq!(i["range"]["start"]["line"], line);
}
#[test]
fn primitive_precedes_boxing() {
    let docs = json!({"Caller.java":"class Caller { Api a; void go(){ a.f(1L); } }","Api.java":"class Api {\n void f(Long x){}\n void f(long x){}\n}"});
    check(&docs, "Caller.java", "f(1L)", "Api.java", 2);
}

#[test]
fn inherited_properties() {
    let docs = json!({
"pom.xml":"<project><groupId>g</groupId><artifactId>root</artifactId><properties><api.name>api</api.name></properties></project>",
"app/pom.xml":"<project><parent><groupId>g</groupId><artifactId>root</artifactId></parent><artifactId>app</artifactId><dependencies><dependency><groupId>${project.groupId}</groupId><artifactId>${api.name}</artifactId></dependency></dependencies></project>",
"api/pom.xml":"<project><groupId>g</groupId><artifactId>api</artifactId></project>",
"app/Caller.java":"class Caller { Api a; void go(){a.run();} }",
"api/Api.java":"interface Api {void run();}"});
    check(&docs, "app/Caller.java", "run()", "api/Api.java", 0);
}

#[test]
fn bom_scope() {
    let mut docs = json!({
"bom/pom.xml":"<project><groupId>g</groupId><artifactId>bom</artifactId><dependencyManagement><dependencies><dependency><groupId>g</groupId><artifactId>api</artifactId><scope>test</scope></dependency></dependencies></dependencyManagement></project>",
"app/pom.xml":"<project><groupId>g</groupId><artifactId>app</artifactId><dependencyManagement><dependencies><dependency><groupId>g</groupId><artifactId>bom</artifactId><type>pom</type><scope>import</scope></dependency></dependencies></dependencyManagement><dependencies><dependency><groupId>g</groupId><artifactId>api</artifactId></dependency></dependencies></project>",
"api/pom.xml":"<project><groupId>g</groupId><artifactId>api</artifactId></project>",
"app/src/main/java/C.java":"class C { Api a; void go(){a.run();} }",
"app/src/test/java/T.java":"class T { Api a; void go(){a.run();} }",
"api/src/main/java/Api.java":"interface Api {void run();}"});
    assert_eq!(
        query(&docs, "app/src/main/java/C.java", "run()")["items"],
        json!([])
    );
    check(
        &docs,
        "app/src/test/java/T.java",
        "run()",
        "api/src/main/java/Api.java",
        0,
    );
    // A consumer property cannot change an imported BOM's own dependency scope.
    docs["bom/pom.xml"] = json!(
        docs["bom/pom.xml"]
            .as_str()
            .unwrap()
            .replace(
                "<dependencyManagement>",
                "<properties><visibility>test</visibility></properties><dependencyManagement>"
            )
            .replace("<scope>test</scope>", "<scope>${visibility}</scope>")
    );
    docs["app/pom.xml"] = json!(docs["app/pom.xml"].as_str().unwrap().replace(
        "<dependencyManagement>",
        "<properties><visibility>compile</visibility></properties><dependencyManagement>"
    ));
    assert_eq!(
        query(&docs, "app/src/main/java/C.java", "run()")["items"],
        json!([])
    );
    check(
        &docs,
        "app/src/test/java/T.java",
        "run()",
        "api/src/main/java/Api.java",
        0,
    );
    // Local management takes precedence over the imported scope.
    docs["app/pom.xml"] = json!(docs["app/pom.xml"].as_str().unwrap()
        .replace("</dependencies></dependencyManagement>", "<dependency><groupId>g</groupId><artifactId>api</artifactId><scope>compile</scope></dependency></dependencies></dependencyManagement>"));
    check(
        &docs,
        "app/src/main/java/C.java",
        "run()",
        "api/src/main/java/Api.java",
        0,
    );
    docs["app/pom.xml"] = json!(
        "<project><parent><groupId>g</groupId><artifactId>bom</artifactId></parent><artifactId>app</artifactId><dependencyManagement><dependencies><dependency><groupId>g</groupId><artifactId>api</artifactId><version>2</version></dependency></dependencies></dependencyManagement><dependencies><dependency><groupId>g</groupId><artifactId>api</artifactId></dependency></dependencies></project>"
    );
    assert_eq!(
        query(&docs, "app/src/main/java/C.java", "run()")["items"],
        json!([])
    );
    check(
        &docs,
        "app/src/test/java/T.java",
        "run()",
        "api/src/main/java/Api.java",
        0,
    );
}

#[test]
fn spring_choice() {
    for (qualifier, target) in [("", "A.java"), ("@Qualifier(\"special\")", "B.java")] {
        let docs = json!({"C.java":format!("class C {{ @Autowired {qualifier} Api api; }}"),"A.java":"@Primary @Service class A implements Api {}","B.java":"@Service(\"special\") class B implements Api {}"});
        check(&docs, "C.java", "api;", target, 0);
    }
}

#[test]
fn constructor_factory() {
    let docs = json!({"C.java":"class C { @Autowired C(@Qualifier(\"fast\") Api api){} }","Config.java":"@Configuration class Config {\n@Bean(\"fast\") Api make(){return null;} }"});
    check(&docs, "C.java", "api)", "Config.java", 1);
}

#[test]
fn spring_routes() {
    let docs = json!({"C.java":r#"@RequestMapping("/brand") class C {
@RequestMapping(value = "/listAll", method = RequestMethod.GET) void list(){}
@GetMapping(value={"/","/{id}"}) void get(){}
@PostMapping void create(){}
}"#});
    let p = create_provider("W", 1, "file:///src/", &docs).unwrap();
    let a=p.query(&json!({"contract":"H1","operation":"routes","workspaceId":"W","sessionId":"S","requestId":"r","revision":1,"query":"/brand"}));
    assert_eq!(
        a["items"][3]["range"],
        json!({
            "start":{"line":3,"character":0},"end":{"line":3,"character":12}
        })
    );
    let routes: Vec<_> = a["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| json!([v["method"], v["path"]]))
        .collect();
    assert_eq!(
        routes,
        json!([
            ["GET", "/brand/listAll"],
            ["GET", "/brand/"],
            ["GET", "/brand/{id}"],
            ["POST", "/brand"]
        ])
        .as_array()
        .unwrap()
        .clone()
    );
}

#[test]
fn xml_links() {
    let docs = json!({"Mapper.xml":r#"<mapper namespace="m.Mapper">
<sql id="cols">id,name</sql>
<resultMap id="row" type="m.User"/>
<select id="list" resultMap="row"><include refid="cols"/></select>
</mapper>"#});
    check(&docs, "Mapper.xml", "cols\"/>", "Mapper.xml", 1);
    check(&docs, "Mapper.xml", "row\"><", "Mapper.xml", 2);
}

#[test]
fn xml_types() {
    let docs = json!({"User.java":"package m; public class User {\n Long id; }","M.xml":r#"<mapper namespace="m.Mapper">
<resultMap id="row" type="m.User"><id property="id" column="id"/></resultMap>
<select id="byId" parameterType="m.User" resultType="m.User">select * from u where id=#{id}</select></mapper>"#});
    check(&docs, "M.xml", "User\"><id", "User.java", 0);
    check(&docs, "M.xml", "id\" column", "User.java", 1);
    check(&docs, "M.xml", "id}", "User.java", 1);
}

#[test]
fn list_element() {
    let docs = json!({"C.java":"package p; import java.util.List; import m.User; class C { List<User> users; void go(){users.get(0).save();} }","User.java":"package m; public class User { void save(){} }"});
    check(&docs, "C.java", "save()", "User.java", 0);
}

#[test]
fn static_import() {
    let docs = json!({"C.java":"import static m.Tools.save; class C {void go(){save(1);} }","Tools.java":"package m; public class Tools {public static void save(int i){} }"});
    check(&docs, "C.java", "save(1)", "Tools.java", 0);
}

#[test]
fn constructor() {
    let docs = json!({"C.java":"import m.Tools; class C {void go(){new Tools(1);} }","Tools.java":"package m; public class Tools { public Tools(String s){}\n public Tools(int i){} }"});
    check(&docs, "C.java", "Tools(1)", "Tools.java", 1);
}

#[test]
fn config_keys() {
    let docs = json!({"C.java":r#"class C { @Value("${mail.apiKey:secret}") String key; }"#,
"application.yml":"mail:\n  api-key: secret","application-dev.properties":"mail.api_key=secret"});
    let a = query(&docs, "C.java", "mail.apiKey");
    assert_eq!(a["items"].as_array().unwrap().len(), 2, "{a}");
    assert_eq!(a["status"], "partial");
    assert!(!a.to_string().contains("secret"));
}

#[test]
fn configuration_properties() {
    let docs = json!({"Mail.java":r#"@ConfigurationProperties(prefix="app.mail") class Mail { String apiKey; }"#,"application.yaml":"app:\n  mail:\n    api-key: redacted"});
    check(&docs, "Mail.java", "apiKey;", "application.yaml", 2);
}

#[test]
fn lombok_fluent() {
    let docs = json!({"User.java":"import lombok.Data; import lombok.experimental.Accessors; @Data @Accessors(fluent=true) class User {\nString name; }","C.java":"class C { User user; void go(){ user.name(); user.name(\"x\"); } }"});
    check(&docs, "C.java", "name()", "User.java", 1);
    check(&docs, "C.java", "name(\"x", "User.java", 1);
}

#[test]
fn lombok_builder() {
    let docs = json!({"User.java":"import lombok.Builder; @Builder class User {\nString name; }","C.java":"class C { void go(){ User.builder().name(\"X\").build(); } }"});
    check(&docs, "C.java", "name(\"X", "User.java", 1);
    check(&docs, "C.java", "build()", "User.java", 0);
}

#[test]
fn lombok_log() {
    let docs = json!({"C.java":"import lombok.extern.slf4j.Slf4j;\n@Slf4j\nclass C { void go(){ log.info(\"hello\"); } }"});
    check(&docs, "C.java", "log.info", "C.java", 1);
}

#[test]
fn qualified_overload() {
    let docs = json!({"C.java":"import a.Value; class C { Api api; void go(Value v){ api.save(v); } }","Api.java":"class Api {\nvoid save(a.Value v){}\nvoid save(b.Value v){} }"});
    check(&docs, "C.java", "save(v)", "Api.java", 1);
}

#[test]
fn transitive_implementation() {
    let docs = json!({"C.java":"interface Api {void run();} interface Child extends Api {} class Worker implements Child {\npublic void run(){} }"});
    let p = create_provider("W", 1, "file:///src/", &docs).unwrap();
    let a=p.query(&json!({"contract":"H1","operation":"implementation","workspaceId":"W","sessionId":"S","revision":1,"requestId":"1","document":{"uri":"file:///src/C.java","version":1},"position":{"line":0,"character":20}}));
    assert_eq!(a["items"][0]["range"]["start"]["line"], 1, "{a}");
}

#[test]
fn interface_type_implementation() {
    let docs = json!({"C.java":"interface Api {}\nclass Impl implements Api {}"});
    let p = create_provider("W", 1, "file:///src/", &docs).unwrap();
    let a=p.query(&json!({"contract":"H1","operation":"implementation","workspaceId":"W","sessionId":"S","revision":1,"requestId":"1","document":{"uri":"file:///src/C.java","version":1},"position":{"line":0,"character":10}}));
    assert_eq!(a["items"][0]["name"], "Impl");
}

#[test]
fn type_use() {
    let docs = json!({"C.java":"import m.Api; class C { Api api; void go(Api a){} }","Api.java":"package m; public interface Api {}"});
    check(&docs, "C.java", "Api api", "Api.java", 0);
    check(&docs, "C.java", "Api a)", "Api.java", 0);
}

#[test]
fn type_references() {
    let docs = json!({"C.java":"interface Api {} class C { Api a; Api b; }"});
    let p = create_provider("W", 1, "file:///src/", &docs).unwrap();
    let a=p.query(&json!({"contract":"H1","operation":"references","workspaceId":"W","sessionId":"S","revision":1,"requestId":"1","includeDeclaration":false,"document":{"uri":"file:///src/C.java","version":1},"position":{"line":0,"character":10}}));
    assert_eq!(a["items"].as_array().unwrap().len(), 2);
}

#[test]
fn local_constructor_argument_disambiguates_overload() {
    let docs = json!({"Service.java":"import model.Menu; class Service {
        void list(Long id){ list(new Menu(), id); }
        void list(fake.Menu m, Long id){}
        void list(Menu m, Long id){}
        void fallback(Object m){}
        void go(){ fallback(new Menu()); }
    }"});
    check(&docs, "Service.java", "list(new", "Service.java", 3);
    let uncertain = query(&docs, "Service.java", "fallback(new");
    assert_eq!(uncertain["status"], "partial");
    assert_eq!(uncertain["items"][0]["confidence"], "inferred");
}

#[test]
fn direct_scope_from_parent_property() {
    let docs = json!({
        "pom.xml":"<project><groupId>g</groupId><artifactId>root</artifactId><properties><api.scope>test</api.scope></properties></project>",
        "app/pom.xml":"<project><parent><groupId>g</groupId><artifactId>root</artifactId></parent><artifactId>app</artifactId><dependencies><dependency><groupId>g</groupId><artifactId>api</artifactId><scope>${api.scope}</scope></dependency></dependencies></project>",
        "api/pom.xml":"<project><groupId>g</groupId><artifactId>api</artifactId></project>",
        "app/src/main/java/C.java":"class C { Api a; void go(){a.run();} }",
        "app/src/test/java/T.java":"class T { Api a; void go(){a.run();} }",
        "api/src/main/java/Api.java":"interface Api {void run();}"
    });
    assert_eq!(
        query(&docs, "app/src/main/java/C.java", "run()")["items"],
        json!([])
    );
    check(
        &docs,
        "app/src/test/java/T.java",
        "run()",
        "api/src/main/java/Api.java",
        0,
    );
}

#[test]
fn non_exported_maven_dependencies() {
    for (edge, exported) in [
        ("<optional>true</optional>", false),
        ("<optional>${hide}</optional>", false),
        ("<scope>provided</scope>", false),
        ("<optional>false</optional>", true),
    ] {
        let mut docs = json!({
            "app/pom.xml":"<project><groupId>g</groupId><artifactId>app</artifactId><dependencies><dependency><groupId>g</groupId><artifactId>lib</artifactId></dependency></dependencies></project>",
            "lib/pom.xml":format!("<project><groupId>g</groupId><artifactId>lib</artifactId><properties><hide>true</hide></properties><dependencies><dependency><groupId>g</groupId><artifactId>api</artifactId>{edge}</dependency></dependencies></project>"),
            "api/pom.xml":"<project><groupId>g</groupId><artifactId>api</artifactId></project>",
            "api/src/main/java/Api.java":"interface Api {void run();}",
            "lib/src/main/java/L.java":"class L {Api a; void f(){a.run();}}",
            "app/src/main/java/C.java":"class C {Api a; void f(){a.run();}}"
        });
        let target = "api/src/main/java/Api.java";
        check(&docs, "lib/src/main/java/L.java", "run()", target, 0);
        let caller = "app/src/main/java/C.java";
        if exported {
            check(&docs, caller, "run()", target, 0)
        } else {
            assert_eq!(query(&docs, caller, "run()")["items"], json!([]), "{edge}");
            docs["app/pom.xml"]=json!(docs["app/pom.xml"].as_str().unwrap().replace("</dependencies>","<dependency><groupId>g</groupId><artifactId>api</artifactId></dependency></dependencies>"));
            check(&docs, caller, "run()", target, 0);
        }
    }
}

#[test]
fn nested_map_key_keeps_value_owner() {
    let docs = json!({"C.java":"package p; import java.util.Map; import m.User; class C { Map<Map<String, Long>, User> users; void go(Map<String,Long> key){users.get(key).save();} }","User.java":"package m; public class User { public void save(){} }","Other.java":"package p; class Other { void save(){} }"});
    check(&docs, "C.java", "save()", "User.java", 0);
}

#[test]
fn nested_map_value_must_not_alias_a_local_class() {
    for ty in ["T", "java.lang.reflect.Method"] {
        let docs = json!({"C.java":format!("package p; import java.util.Map; class C<T> {{ Map<Map<String, Long>, {ty}> users; void go(Map<String,Long> key){{users.get(key).save();}} }}"),"T.java":"package p; class T { void save(){} }","Method.java":"package reflect; public class Method { public void save(){} }"});
        assert_eq!(query(&docs, "C.java", "save()")["items"], json!([]), "{ty}");
    }
}

#[test]
fn lombok_boolean_prefix() {
    let docs = json!({"C.java":"class C { Flag f; void go(boolean active){ f.isEnabled(); f.setEnabled(active); f.isIsEnabled(); f.setIsEnabled(true); f.getIsReady(); f.isReady(); f.isIsland(); } }",
        "Flag.java":"import lombok.Data; @Data class Flag {\n boolean isEnabled;\n Boolean isReady;\n boolean island;\n}"});
    for (call, line) in [
        ("isEnabled()", 1),
        ("setEnabled(", 1),
        ("getIsReady()", 2),
        ("isIsland()", 3),
    ] {
        let result = query(&docs, "C.java", call);
        assert_eq!(result["status"], "ok");
        assert_eq!(result["items"].as_array().unwrap().len(), 1, "{result}");
        let item = &result["items"][0];
        assert_eq!(item["confidence"], "exact");
        assert_eq!(item["uri"], "file:///src/Flag.java");
        assert_eq!(item["range"]["start"]["line"], line);
    }
    for call in ["isIsEnabled()", "setIsEnabled(", "isReady()"] {
        assert_eq!(query(&docs, "C.java", call)["items"], json!([]), "{call}");
    }
    let mut invalid = docs.clone();
    invalid["C.java"] = json!("class C { Flag f; void go(String value){ f.setEnabled(value); } }");
    assert_eq!(query(&invalid, "C.java", "setEnabled(")["items"], json!([]));
    invalid["C.java"] = docs["C.java"].clone();
    invalid["Flag.java"] =
        json!("import lombok.Data; @Data class Flag { final boolean isEnabled = true; }");
    assert_eq!(query(&invalid, "C.java", "setEnabled(")["items"], json!([]));
    for (field, call) in [
        ("static boolean isEnabled;", "isEnabled()"),
        (
            "@lombok.Getter(lombok.AccessLevel.NONE) boolean isEnabled;",
            "isEnabled()",
        ),
        (
            "@lombok.Setter(lombok.AccessLevel.NONE) boolean isEnabled;",
            "setEnabled(",
        ),
        (
            "boolean isEnabled; boolean getEnabled(){return false;}",
            "isEnabled()",
        ),
    ] {
        invalid["Flag.java"] = json!(format!(
            "import lombok.Data; @Data class Flag {{ {field} }}"
        ));
        assert_eq!(
            query(&invalid, "C.java", call)["items"],
            json!([]),
            "{field}"
        );
    }
    let mut conflict = docs.clone();
    conflict["Flag.java"] =
        json!("import lombok.Data; @Data class Flag { boolean enabled; boolean isEnabled; }");
    assert_eq!(
        query(&conflict, "C.java", "isEnabled()")["items"],
        json!([])
    );
}

#[test]
fn nested_select_definition() {
    let docs = json!({"Dao.xml":r#"<mapper namespace="p.Dao">
<resultMap id="parent" type="p.Parent">
<collection property="children" select="children"/>
<association property="owner" select="p.Other.owner"/>
<association property="missing" select="missing"/>
</resultMap>
<select id="children">select 1</select>
<update id="missing">update t set x=1</update>
</mapper>"#,
"Other.xml":r#"<mapper namespace="p.Other"><select id="children"/><select id="owner"/></mapper>"#,
"Dao.java":"package p; interface Dao { void children(); void missing(); }"});
    check(&docs, "Dao.xml", "children\"/>", "Dao.xml", 6);
    check(&docs, "Dao.xml", "owner\"/>", "Other.xml", 0);
    assert_eq!(query(&docs, "Dao.xml", "missing\"/>")["items"], json!([]));
    check(&docs, "Dao.xml", "children\">select", "Dao.java", 0);
    let mut vendor = docs.clone();
    vendor["Other.xml"] =
        json!(r#"<mapper namespace="p.Other"><select id="owner" databaseId="oracle"/></mapper>"#);
    let page = query(&vendor, "Dao.xml", "owner\"/>");
    assert_eq!(page["status"], "partial");
    assert_eq!(page["items"][0]["confidence"], "inferred");
}

#[test]
#[ignore = "requires authorized mall snapshot"]
fn mall_nested_selects() {
    let xml=std::fs::read_to_string("target/real/mall-dcaa93b3150352e5044708d7211b5bed0af4509f/mall-admin/src/main/resources/dao/PmsProductDao.xml").unwrap();
    let docs = json!({"Dao.xml":xml});
    for (name, line) in [
        ("selectSubjectProductRelationByProductId", 37),
        ("selectPrefrenceAreaProductRelationByProductId", 40),
    ] {
        check(&docs, "Dao.xml", name, "Dao.xml", line);
    }
}

#[test]
fn nested_select_draft_is_private() {
    let caller = r#"<mapper namespace="p.Dao"><resultMap id="items" type="p.Row"><collection property="items" select="p.Other.rows"/></resultMap></mapper>"#;
    let docs = json!({"Dao.xml":caller, "Other.xml":r#"<mapper namespace="p.Other"><select id="rows"/></mapper>"#});
    let mut p = create_provider("W", 1, "file:///src/", &docs).unwrap();
    let target = "file:///src/Other.xml";
    let request = |session: &str| json!({"contract":"H1","workspaceId":"W","revision":1,"sessionId":session,"requestId":"r","operation":"definition","document":{"uri":"file:///src/Dao.xml","version":1},"position":{"line":0,"character":caller.find("rows").unwrap()}});
    assert_eq!(p.query(&request("A"))["items"][0]["uri"], target);
    p.change(
        "A",
        target,
        2,
        r#"<mapper namespace="p.Other"><select id="renamed"/></mapper>"#,
    )
    .unwrap();
    assert_eq!(p.query(&request("A"))["items"], json!([]));
    assert_eq!(p.query(&request("B"))["items"][0]["uri"], target);
    p.close("A", target);
    assert_eq!(p.query(&request("A"))["items"][0]["uri"], target);
}

#[test]
fn mapper_result_alias_requires_return_evidence() {
    let mut docs = json!({
        "Mapper.xml":r#"<mapper namespace="p.Mapper">
<resultMap id="row" type="User"><result property="userName" column="user_name"/></resultMap>
<select id="load" resultMap="row"/>
</mapper>"#,
        "Mapper.java":"package p; import model.User; public interface Mapper { User load(Long id); }",
        "User.java":"package model; public class User { public String userName; }",
        "Fake.java":"package fake; public class User { public String userName; }"});
    for key in ["User", "userName"] {
        let result = query(&docs, "Mapper.xml", key);
        assert_eq!(result["items"].as_array().unwrap().len(), 1, "{result}");
        assert_eq!(result["items"][0]["uri"], "file:///src/User.java");
        assert_eq!(result["status"], "partial");
        assert_eq!(result["items"][0]["confidence"], "inferred");
    }
    for source in [
        "package p; interface Mapper { model.User other(); }",
        "package other; interface Mapper { model.User load(); }",
        "package p; interface Mapper { fake.Other load(); }",
    ] {
        docs["Mapper.java"] = json!(source);
        assert_eq!(query(&docs, "Mapper.xml", "userName")["items"], json!([]));
    }
    let mut test_only = docs.clone();
    test_only["src/test/java/p/Mapper.java"] =
        json!("package p; interface Mapper { model.User load(); }");
    assert_eq!(
        query(&test_only, "Mapper.xml", "userName")["items"],
        json!([])
    );
    let default_package = json!({"Mapper.xml":r#"<mapper namespace="Mapper"><resultMap id="row" type="user"><result property="userName"/></resultMap><select id="load" resultMap="row"/></mapper>"#,
       "Mapper.java":"interface Mapper { User load(); }","User.java":"class User { String userName; }"});
    for key in ["user\"", "userName"] {
        let page = query(&default_package, "Mapper.xml", key);
        assert_eq!(page["items"][0]["uri"], "file:///src/User.java", "{page}");
        assert_eq!(page["status"], "partial");
    }
}

#[test]
#[ignore = "requires authorized RuoYi snapshot"]
fn ruoyi_mapper_result_alias() {
    let root =
        std::path::Path::new("target/real/RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981");
    let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap();
    let docs = json!({"User.xml":read("ruoyi-system/src/main/resources/mapper/system/SysUserMapper.xml"),
        "SysUserMapper.java":read("ruoyi-system/src/main/java/com/ruoyi/system/mapper/SysUserMapper.java"),
        "BaseEntity.java":read("ruoyi-common/src/main/java/com/ruoyi/common/core/domain/BaseEntity.java"),
        "SysUser.java":read("ruoyi-common/src/main/java/com/ruoyi/common/core/domain/entity/SysUser.java")});
    for (needle, line) in [("SysUser\" id=", 22), ("userName\"", 36)] {
        let result = query(&docs, "User.xml", needle);
        assert_eq!(result["status"], "partial");
        assert_eq!(result["items"].as_array().unwrap().len(), 1);
        assert_eq!(result["items"][0]["uri"], "file:///src/SysUser.java");
        assert_eq!(result["items"][0]["range"]["start"]["line"], line);
    }
    for (name, line, col) in [
        ("createBy", 24, 19),
        ("createTime", 28, 17),
        ("updateBy", 31, 19),
        ("updateTime", 35, 17),
        ("remark", 38, 19),
    ] {
        let result = query(&docs, "User.xml", &format!("{name}\""));
        assert_eq!(result["status"], "partial");
        assert_eq!(result["items"].as_array().unwrap().len(), 1, "{result}");
        let item = &result["items"][0];
        assert_eq!(item["uri"], "file:///src/BaseEntity.java");
        assert_eq!(item["range"]["start"], json!({"line":line,"character":col}));
    }
}

#[test]
fn mapper_inherited_property_follows_visible_superclass() {
    let mut docs = json!({
        "Mapper.xml":r#"<mapper namespace="p.Mapper"><resultMap id="row" type="User"><result property="createBy"/></resultMap><select id="load" resultMap="row"/></mapper>"#,
        "Mapper.java":"package p; public interface Mapper { model.User load(); }",
        "User.java":"package model; import shared.Audit; public class User extends Audit<Long> {}",
        "Audit.java":"package shared; public class Audit<T> extends Base<T> {}",
        "Base.java":"package shared; public class Base<T> { private T createBy; }",
        "Fake.java":"package model; public class Base { private String createBy; }",
        "src/test/java/TestBase.java":"package shared; public class Base { private String createBy; }"});
    let check_target = |docs: &Value, path: &str| {
        let result = query(docs, "Mapper.xml", "createBy");
        assert_eq!(result["items"].as_array().unwrap().len(), 1, "{result}");
        assert_eq!(result["items"][0]["uri"], format!("file:///src/{path}"));
        assert_eq!(result["status"], "partial");
        assert_eq!(result["items"][0]["confidence"], "inferred");
    };
    check_target(&docs, "Base.java");
    let mut provider = create_provider("W", 1, "file:///src/", &docs).unwrap();
    let session = |id: &str| json!({"contract":"H1","operation":"definition","workspaceId":"W","sessionId":id,"revision":1,"requestId":"q","document":{"uri":"file:///src/Mapper.xml","version":1},"position":{"line":0,"character":docs["Mapper.xml"].as_str().unwrap().find("createBy").unwrap()}});
    let audit = "file:///src/Audit.java";
    provider
        .change("A", audit, 2, "package shared; public class Audit<T> {}")
        .unwrap();
    assert_eq!(provider.query(&session("A"))["items"], json!([]));
    assert_eq!(
        provider.query(&session("B"))["items"][0]["uri"],
        "file:///src/Base.java"
    );
    provider.close("A", audit);
    assert_eq!(
        provider.query(&session("A"))["items"][0]["uri"],
        "file:///src/Base.java"
    );
    docs["Audit.java"] =
        json!("package shared; public class Audit<T> extends Base<T> { private T createBy; }");
    check_target(&docs, "Audit.java");
    docs["User.java"] = json!("package model; public class User extends missing.Audit {}");
    assert_eq!(query(&docs, "Mapper.xml", "createBy")["items"], json!([]));
    docs["User.java"] =
        json!("package model; public class User extends Loop {} class Loop extends User {}");
    assert_eq!(query(&docs, "Mapper.xml", "createBy")["items"], json!([]));
}

#[test]
fn unfinished_class_keeps_type_reference_and_reports_syntax_gap() {
    let docs = json!({"C.java":"interface Api {}\r\nclass C {\r\n  /*\u{1F600}*/ Api value;"});
    let p = create_provider("W", 1, "file:///src/", &docs).unwrap();
    let page = p.query(&json!({
        "contract":"H1","operation":"references","workspaceId":"W","sessionId":"S",
        "revision":1,"requestId":"1","includeDeclaration":false,
        "document":{"uri":"file:///src/C.java","version":1},"position":{"line":0,"character":10}
    }));
    assert_eq!(page["status"], "partial", "{page}");
    assert_eq!(page["complete"], false);
    assert_eq!(page["items"].as_array().unwrap().len(), 1, "{page}");
    assert_eq!(
        page["items"][0]["range"],
        json!({"start":{"line":2,"character":9},"end":{"line":2,"character":12}})
    );
}
