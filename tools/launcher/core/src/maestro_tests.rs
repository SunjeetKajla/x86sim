use super::*;

/// An element of a tree: its text, identifier, place and parent
fn node(label: &str, id: &str, [x, y, w, h]: [i64; 4], parent: Option<usize>) -> Node {
    let some = |s: &str| Some(s.to_string()).filter(|s| !s.is_empty());
    Node { label: some(label), id: some(id), at: [x, y, x + w, y + h], enabled: true, parent, ..Default::default() }
}

fn el(_: &str, _: &str, label: &str, id: &str, [x, y, w, h]: [f64; 4]) -> Node {
    node(label, id, [x as i64, y as i64, w as i64, h as i64], None)
}

/// A phone that shows one screen per tap made on it
#[derive(Default)]
struct Fake {
    screens: Vec<Vec<Node>>,
    /// over the app on the first screen: SpringBoard's question
    question: Vec<El>,
    calls: Vec<String>,
    cleared: usize,
}

impl rules::Eyes for Fake {
    fn look(&mut self) -> Result<crate::ax::Snapshot> {
        let role = |n: &Node| El { r: "e1".into(), role: "text".into(), label: n.label.clone(), enabled: true, layer: "app".into(), ..Default::default() };
        Ok(crate::ax::Snapshot { front: vec!["a".into()], screen: (400.0, 800.0), elements: self.screens.first().into_iter().flatten().map(role).collect(), ..Default::default() })
    }
    fn requests(&mut self, _: &str, _: &str, _: f64) -> Vec<String> {
        vec![]
    }
    fn capture(&mut self, _: &str, _: bool) -> Result<bool> {
        Ok(false)
    }
}

impl flow::Phone for Fake {
    fn taps(&mut self, at: (f64, f64), n: u32, _: Duration) -> Result<()> {
        self.calls.push(format!("taps {at:?} x{n}"));
        Ok(())
    }
    fn name(&self) -> String {
        "fake".into()
    }
    fn check(&self, _: &str, _: &Value) -> Result<()> {
        Ok(())
    }
    fn call(&mut self, tool: &str, args: &Value) -> Result<String> {
        self.calls.push(format!("{tool} {args}"));
        if tool == "tap" && self.screens.len() > 1 {
            self.screens.remove(0);
        }
        Ok(String::new())
    }
    fn screen(&mut self) -> String {
        "the screen".into()
    }
    fn crash_mark(&mut self, _: &str) -> Option<String> {
        None
    }
    fn restore(&mut self, _: &str) -> Result<String> {
        bail!("no")
    }
    fn restart(&mut self) -> Result<String> {
        bail!("no")
    }
    fn erase(&mut self) -> Result<String> {
        bail!("no")
    }
}

impl Phone for Fake {
    fn tree(&mut self, _: bool) -> Result<Tree> {
        let elements = if self.screens.len() > 1 { self.question.clone() } else { vec![] };
        Ok(Tree { nodes: self.screens.first().cloned().unwrap_or_default(), snap: crate::ax::Snapshot { screen: (400.0, 800.0), elements, ..Default::default() } })
    }
    fn swipe(&mut self, from: (f64, f64), to: (f64, f64), ms: u64) -> Result<()> {
        self.calls.push(format!("swipe {from:?} {to:?} {ms}"));
        Ok(())
    }
    fn clear_app(&mut self, _: &str) -> Result<()> {
        self.cleared += 1;
        Ok(())
    }
}

fn flow_of(text: &str) -> Result<Flow> {
    Flow::parse(text, Path::new("/nowhere/t.yaml"), &[])
}

fn play(text: &str, screens: Vec<Vec<Node>>) -> (Report, Fake) {
    let mut p = Fake { screens, ..Default::default() };
    let env = BTreeMap::from([("WHO".to_string(), "Ann".to_string())]);
    (run(&flow_of(text).unwrap(), &env, &[], None, &mut p), p)
}

fn statuses(r: &Report) -> Vec<&str> {
    r.steps.iter().map(|s| s.status.as_str()).collect()
}

#[test]
fn scalars_stay_as_written() {
    let d = documents("a: 0612\nb: 1.10\nn: 3\nc: true\nd: 'true'\ne:\nf: &x [1, 2]\ng: *x\n").unwrap();
    assert_eq!(d, [json!({"a": "0612", "b": "1.10", "n": 3, "c": true, "d": "true", "e": null, "f": [1, 2], "g": [1, 2]})]);
}

#[test]
fn what_is_no_maestro_flow_is_said() {
    for (text, want) in [
        ("appId: a\n---\n- tapOm: x\n", "no such Maestro command"),
        ("appId: a\n---\n- tapOn:\n    txet: x\n", "no argument"),
        ("appId: a\n---\n- repeat:\n    times: 2\n", "a file or commands"),
        ("url: https://x\n---\n- back\n", "web flow"),
        ("appId: a\n", "not a Maestro flow"),
    ] {
        let e = format!("{:#}", flow_of(text).unwrap_err());
        assert!(e.contains(want), "{text}: {e}");
    }
    // what x86Sim cannot do fails before anything runs; not when it is for another platform
    let ai = "- assertWithAI: looks fine\n";
    let (r, p) = play(&format!("appId: a\n---\n- launchApp\n{ai}"), vec![]);
    assert_eq!(r.failure.unwrap().kind, "invalid");
    assert!(p.calls.is_empty());
    assert!(play(&format!("appId: a\n---\n- runFlow:\n    when:\n      platform: Android\n    commands:\n    {ai}"), vec![]).0.ok);
}

/// What Maestro 2.14 answers to the same questions on Apple's simulator
#[test]
fn selectors_match_as_maestros() {
    let mut els = vec![
        node("", "the.table", [0, 0, 400, 800], None),
        node("", "row.1", [0, 100, 400, 50], Some(0)),
        node("Item 1", "", [10, 110, 100, 20], Some(1)),
        node("iPhone, new", "", [200, 110, 90, 20], Some(1)),
        node("Delete", "del", [300, 110, 80, 30], Some(1)),
        node("Delete", "", [320, 115, 40, 20], Some(4)),
        node("", "com.x:id/row2", [0, 150, 400, 50], Some(0)),
        node("Item 2\nof two", "", [10, 160, 100, 20], Some(6)),
        node("Delete", "del", [300, 160, 80, 30], Some(6)),
        node("\u{c4}rger", "", [0, 900, 400, 400], Some(0)),
        node("", "mail", [0, 300, 400, 40], None),
        node("Don\u{2019}t Allow", "", [0, 350, 40, 40], None),
    ];
    els[10].hint = Some("E-mail".into());
    let all: Vec<usize> = (0..els.len()).collect();
    let hits = |sel: Value| select(&sel, &els, &all).unwrap();
    // the whole text, any case; a part needs .*; each text of a row by itself
    assert_eq!(hits(json!("item 1")), [2]);
    assert!(hits(json!("Item")).is_empty() && hits(json!("Item 1, iPhone, new")).is_empty());
    assert_eq!(hits(json!("iPhone, new")), [3]);
    // a line break is also a space; letters beyond ASCII in any case; no other quotes; a row out of view counts
    assert_eq!(hits(json!("Item 2 of two")), [7]);
    assert_eq!(hits(json!("\u{e4}.*")), [9]);
    assert!(hits(json!("Don't Allow")).is_empty());
    // an empty field by its placeholder
    assert_eq!(hits(json!("E-mail")), [10]);
    // a button and the text in it: the innermost
    assert_eq!(hits(json!("Delete")), [5, 8]);
    assert_eq!(hits(json!({"id": "row2"})), [6]);
    assert_eq!(hits(json!({"id": "ROW\\.\\d"})), [1]);
    assert_eq!(hits(json!({"text": "Delete", "index": 1})), [8]);
    assert_eq!(hits(json!({"text": "Delete", "index": "-1"})), [8]);
    assert_eq!(hits(json!({"text": "Delete", "below": "iPhone.*"})), [5, 8]);
    assert_eq!(hits(json!({"text": "Delete", "childOf": {"id": "row.1"}})), [5]);
    assert_eq!(hits(json!({"id": "row.1", "containsChild": "Item 1"})), [1]);
    // (the text in the button matches, which is no child of the row)
    assert!(hits(json!({"id": "row.1", "containsChild": "Delete"})).is_empty());
    assert_eq!(hits(json!({"id": "the.table", "containsDescendants": ["Delete", "Item 1"]})), [0]);
    assert!(hits(json!({"id": "row.1", "containsDescendants": ["Delete", "E-mail"]})).is_empty());
    assert_eq!(hits(json!({"traits": "square"})), [9, 11]);
    assert_eq!(hits(json!({"width": 81, "height": "30", "tolerance": 1})), [4, 8]);
    assert!(select(&json!("(?!x)y"), &els, &all).is_err());
    // no regular expression: the text itself
    assert!(Pattern::of("Total (").unwrap().is("Total ("));
}

#[test]
fn scripts_in_text() {
    assert_eq!(pieces("a ${B} \\${c} ${ {x: '}'}.x }!"), [Ok("a ".into()), Err("B".into()), Ok(" ${c} ".into()), Err("{x: '}'}.x".into()), Ok("!".into())]);
    let mut js = Js { env: BTreeMap::from([("A".to_string(), "1".to_string())]), ..Default::default() };
    assert_eq!(js.fill("${A}/${NOT_SET}").unwrap(), "1/undefined");
    assert!(js.node.is_none(), "a name needs no Node");
}

/// The engine as Maestro's: output lives on, a script's own variables do not, an undeclared name is undefined
#[test]
fn javascript() {
    if crate::dev::which("node").is_none() {
        return;
    }
    let mut js = Js { env: BTreeMap::from([("N".to_string(), "4".to_string())]), copied: Some("seen".into()), ..Default::default() };
    for (script, want) in [
        ("output.n = parseInt(N) + 1", "5"),
        ("var x = 2; function f() { return x * output.n } f()", "10"),
        ("x", "undefined"),
        ("MISSING || 'guest'", "guest"),
        ("maestro.copiedText + ' ' + maestro.platform", "seen ios"),
        ("json('{\"a\": [7]}').a[0]", "7"),
        ("typeof process + typeof require", "undefinedundefined"),
    ] {
        assert_eq!(js.eval(script, None).unwrap().0, want, "{script}");
    }
    assert_eq!(js.eval("console.log('hi', {a: 1}); 1", None).unwrap().1, "hi {\"a\":1}");
    assert!(format!("{:#}", js.eval("nope.x", None).unwrap_err()).contains("TypeError"));
    assert_eq!(js.eval("output.n", None).unwrap().0, "5", "an error does not end the engine");
}

#[test]
fn a_flow_runs() {
    let first = vec![el("e1", "button", "Log in", "", [0.0, 0.0, 100.0, 40.0]), el("e2", "text", "Hi Ann", "", [0.0, 50.0, 100.0, 40.0])];
    let second = vec![el("e3", "text", "Welcome", "", [0.0, 0.0, 100.0, 40.0])];
    let (r, p) = play(
        "appId: com.x\nenv:\n  HELLO: Hi ${WHO}\n---\n- launchApp:\n    clearState: true\n    arguments:\n      debug: true\n      who: Ann\n- assertVisible: ${HELLO}\n- runFlow:\n    when:\n      visible: Log in\n    commands:\n      - tapOn: Log in\n- assertVisible: Wel.*\n- runFlow:\n    when:\n      platform: android\n    commands:\n      - back\n- repeat:\n    times: 2\n    commands:\n      - scroll\n",
        vec![first, second],
    );
    assert!(r.ok, "{}", r.text());
    assert_eq!(statuses(&r), ["passed", "passed", "passed", "passed", "passed", "skipped", "passed", "passed", "passed"]);
    assert_eq!(p.cleared, 1);
    let tools: Vec<&str> = p.calls.iter().map(|c| c.split(' ').next().unwrap()).collect();
    assert_eq!(tools, ["sim_privacy", "app_terminate", "app_launch", "tap", "swipe", "wait", "swipe", "wait"]);
    assert_eq!(p.calls[2], r#"app_launch {"args":["debug","true","-who","Ann"],"bundle_id":"com.x","watch_s":0}"#);
    assert_eq!(p.calls[3], r#"tap {"x":50.0,"y":20.0}"#);
    assert!(r.junit().contains("<skipped message=\"the platform is iOS, not android\" />"), "{}", r.junit());
}

#[test]
fn failures_optional_ones_and_hooks() {
    let screen = || vec![vec![el("e1", "text", "Home", "", [0.0, 0.0, 100.0, 40.0])]];
    let gone = |extra: &str| format!("- extendedWaitUntil:\n    visible: Nope\n    timeout: 1\n{extra}");
    // optional: a warning, and on it goes
    let (r, _) = play(&format!("appId: a\n---\n{}- assertVisible: Home\n", gone("    optional: true\n")), screen());
    assert!(r.ok);
    assert_eq!(statuses(&r), ["warned", "passed"]);
    // a failure ends the flow; onFlowComplete still runs; the report has the innermost step and its screen
    let (r, p) = play(&format!("appId: a\nonFlowComplete:\n  - pressKey: Home\n---\n- runFlow:\n    commands:\n      {}- back\n", gone("").replace('\n', "\n      ").trim_end_matches(' ')), screen());
    assert_eq!(statuses(&r), ["failed", "failed", "skipped", "passed"]);
    let f = r.failure.clone().unwrap();
    assert_eq!((f.step, f.tool.as_str(), f.kind.as_str()), (2, "extendedWaitUntil", "expect"));
    assert_eq!((r.steps[0].screen.as_deref(), r.steps[1].screen.as_deref()), (None, Some("the screen")));
    assert_eq!(p.calls, [r#"press {"button":"home"}"#]);
    // retry: what failed on the way is a warning
    let (r, _) = play(&format!("appId: a\n---\n- retry:\n    maxRetries: 1\n    commands:\n      {}", gone("").replace('\n', "\n      ").trim_end_matches(' ')), screen());
    assert_eq!(statuses(&r), ["failed", "warned", "failed"]);
}

#[test]
fn the_notification_question_is_answered() {
    let of = |r: &str, role: &str, label: &str| El { r: r.into(), role: role.into(), label: Some(label.into()), layer: "system".into(), ..Default::default() };
    let question = vec![of("e1", "text", "\u{201c}X\u{201d} Would Like to Send You Notifications"), of("e2", "button", "Don\u{2019}t Allow")];
    let mut p = Fake { screens: vec![vec![], vec![el("e3", "text", "Home", "", [0.0, 0.0, 100.0, 40.0])]], question, ..Default::default() };
    let r = run(&flow_of("appId: a\n---\n- launchApp:\n    permissions:\n      notifications: deny\n- assertVisible: Home\n").unwrap(), &BTreeMap::new(), &[], None, &mut p);
    assert!(r.ok, "{}", r.text());
    assert_eq!(p.calls.last().unwrap(), r#"tap {"target":"@e2"}"#);
}

#[test]
fn a_folder_by_its_config() {
    let d = crate::dev::tempdir(&std::env::temp_dir(), "maestro-plan").unwrap();
    let write = |f: &str, t: &str| {
        let p = d.0.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, t).unwrap();
    };
    let names = |inc: &[&str]| plan(&d.0, &inc.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &[]).map(|(f, n)| (f.iter().map(|f| f.name.clone()).collect::<Vec<_>>(), n));
    write("b.yaml", "appId: a\ntags: [smoke]\n---\n- back\n");
    write("a.yaml", "appId: a\nname: First\n---\n- runFlow: sub/login.yaml\n");
    write("sub/login.yaml", "appId: a\ntags: [util]\n---\n- back\n");
    // without a config: the folder's own files
    assert_eq!(names(&[]).unwrap(), (vec!["First".to_string(), "b".into()], 0));
    assert_eq!(names(&["smoke"]).unwrap().0, ["b"]);
    write("config.yaml", "flows: ['**']\nexcludeTags: [util]\nexecutionOrder:\n  continueOnFailure: false\n  flowsOrder: [b]\n");
    assert_eq!(names(&[]).unwrap(), (vec!["b".to_string(), "First".into()], 1));
    write("sub/login.yaml", "appId: a\n---\n- runFlow: ../a.yaml\n");
    assert!(format!("{:#}", names(&[]).unwrap_err()).contains("runs itself"));
}

#[test]
fn a_broken_rule_is_the_flows_failure() {
    let page = |t: &str| vec![el("e1", "text", t, "", [0.0, 0.0, 100.0, 40.0])];
    let rules = [json!({"name": "no admin", "never": "Admin"}), json!({"name": "no leftovers", "never": "Bye", "after": {"tap": "Admin"}})];
    let mut p = Fake { screens: vec![page("Home"), page("Admin"), page("Bye")], ..Default::default() };
    let f = flow_of("appId: a\nonFlowComplete:\n  - tapOn: Admin\n---\n- retry:\n    commands:\n      - tapOn:\n          text: Home\n          optional: true\n- back\n").unwrap();
    let r = run(&f, &BTreeMap::new(), &rules, None, &mut p);
    let x = r.failure.clone().unwrap();
    assert_eq!((x.tool.as_str(), x.kind.as_str(), x.step), ("no admin", "rule", 2), "{}", r.text());
    assert_eq!(r.rules.iter().map(|r| r.status.as_str()).collect::<Vec<_>>(), ["broken", "unchecked"]);
}
