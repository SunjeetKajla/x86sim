//! The screen as XCUITest sees it: the tree of the app in front (simax `xctree`, host/simax/simax_tree.m), for what is
//! written against XCUITest's queries: Maestro flows ([`crate::maestro`]). Agents get [`crate::ax`]'s snapshot, one
//! element per thing to read or touch; here a row, its texts and the table around it are elements of their own, and rows
//! scrolled out of view are in it.
use crate::ax::{self, El, Snapshot};
use crate::instance::Instance;
use anyhow::{bail, Result};
use serde_json::json;
use std::time::Duration;

/// XCUIElement.ElementType's switch, toggle and check box
const CHECKABLE: &[u64] = &[12, 40, 41];

#[derive(Debug, Clone, Default)]
pub struct Node {
    pub label: Option<String>,
    pub value: Option<String>,
    pub id: Option<String>,
    /// a field's placeholder
    pub hint: Option<String>,
    /// left, top, right, bottom in whole points, as Maestro takes them
    pub at: [i64; 4],
    pub enabled: bool,
    pub selected: bool,
    pub checked: bool,
    /// the focus engine's focus (tvOS), not a field's
    pub focused: bool,
    /// its place in [`Tree::nodes`]
    pub parent: Option<usize>,
}

impl Node {
    fn placed(mut self, [x, y, w, h]: [f64; 4]) -> Node {
        self.at = [x as i64, y as i64, (x + w) as i64, (y + h) as i64];
        self
    }

    fn of(e: &El, parent: Option<usize>) -> Node {
        let checked = e.role == "switch" && e.value.as_deref() == Some("1");
        Node { label: e.label.clone(), value: e.value.clone(), id: e.id.clone(), enabled: e.enabled, selected: e.selected, checked, parent, ..Default::default() }.placed(e.frame)
    }

    pub fn size(&self) -> (i64, i64) {
        (self.at[2] - self.at[0], self.at[3] - self.at[1])
    }

    /// How much of it is on the screen, 0 to 1
    pub fn shown(&self, screen: (f64, f64)) -> f64 {
        let ([l, t, r, b], (w, h)) = (self.at, (screen.0 as i64, screen.1 as i64));
        if self.size() == (0, 0) {
            return 0.0;
        }
        if l <= 0 && t <= 0 && r >= w && b >= h {
            return 1.0;
        }
        let part = (r.min(w) - l.max(0)).max(0) * (b.min(h) - t.max(0)).max(0);
        part as f64 / (self.size().0 * self.size().1) as f64
    }

    pub fn center(&self) -> (f64, f64) {
        ((self.at[0] + self.at[2]) as f64 / 2.0, (self.at[1] + self.at[3]) as f64 / 2.0)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Tree {
    /// parents before their children
    pub nodes: Vec<Node>,
    /// the snapshot taken with it: what is in front, the screen's size, whether an app was busy
    pub snap: Snapshot,
}

impl Tree {
    /// What tells this screen from another: every element's texts and place
    pub fn signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.nodes.iter().for_each(|n| (&n.label, &n.value, n.at, n.selected).hash(&mut h));
        h.finish()
    }
}

/// The tree of what is in front: alerts and banners over the app first, the app's own tree (on the home screen
/// SpringBoard's), its web pages' content, the status bar last. `modal`: a modal view hides what is behind it.
pub fn tree(inst: &Instance, modal: bool) -> Result<Tree> {
    let snap = ax::snapshot(inst, ax::SnapOpts::default())?;
    let flat = |layer: &str| snap.elements.iter().filter(|e| e.layer == layer && !e.ocr).map(|e| Node::of(e, None)).collect::<Vec<_>>();
    let mut nodes = flat("system");
    // the processes whose content is on screen, the front one first: an app, and a view service's page in it
    let mut pids: Vec<u32> = vec![];
    for e in snap.elements.iter().filter(|e| matches!(e.layer.as_str(), "app" | "home")) {
        if !pids.contains(&e.pid) {
            pids.push(e.pid);
        }
    }
    for pid in pids {
        let v = ax::ask_pid(inst, pid, &json!({"op": "xctree", "modal": modal}), Duration::from_secs(6))?;
        if let Some(e) = v["error"].as_str() {
            bail!("the app's tree: {e}{}", if e.starts_with("unknown op") { " (the device runs parts of an older x86Sim: restart it)" } else { "" });
        }
        let (zoom, base) = (ax::zoom_of(inst, pid), nodes.len());
        let text = |x: &serde_json::Value| x.as_str().map(str::to_string);
        for e in v["elements"].as_array().into_iter().flatten() {
            let f = ax::rect4(&e["frame"]);
            let value = text(&e["value"]);
            let n = Node {
                checked: CHECKABLE.contains(&e["type"].as_u64().unwrap_or(0)) && value.as_deref() == Some("1"),
                label: text(&e["label"]),
                value,
                id: text(&e["id"]),
                hint: text(&e["hint"]),
                enabled: e["enabled"].as_bool().unwrap_or(true),
                selected: e["selected"].as_bool().unwrap_or(false),
                parent: e["parent"].as_u64().map(|p| base + p as usize),
                ..Default::default()
            };
            nodes.push(n.placed(zoom.as_ref().map_or(f, |z| z.rect(f))));
        }
    }
    // a web page's content is in WebKit's process: simax's own elements of it, in the innermost element around them
    // (a paragraph's bold part is no element there, and HTML's ids are not told)
    for e in snap.elements.iter().filter(|e| e.web && e.whole.as_deref() != Some("")) {
        let n = Node { label: e.whole.clone().or(e.label.clone()), id: None, ..Node::of(e, None) };
        let around = nodes.iter().rposition(|o| o.at[0] <= n.at[0] && o.at[1] <= n.at[1] && o.at[2] >= n.at[2] && o.at[3] >= n.at[3]);
        nodes.push(Node { parent: around, ..n });
    }
    if let Some(f) = snap.focus {
        let at = Node::default().placed(f).at;
        nodes.iter_mut().filter(|n| n.at == at).for_each(|n| n.focused = true);
    }
    nodes.extend(flat("status"));
    Ok(Tree { nodes: on_screen(nodes, snap.screen), snap })
}

/// Without the elements less than a tenth of which is on the screen, but for those with a child that stays (Maestro's
/// filterOutOfBounds). A table's rows out of view stay: UIKit gives their texts the table's corner as their place.
fn on_screen(nodes: Vec<Node>, screen: (f64, f64)) -> Vec<Node> {
    let mut keep: Vec<bool> = nodes.iter().map(|n| n.shown(screen) >= 0.1).collect();
    // children come after their parents
    for i in (0..nodes.len()).rev() {
        if let (true, Some(p)) = (keep[i], nodes[i].parent) {
            keep[p] = true;
        }
    }
    let mut place = vec![0; nodes.len()];
    let mut out = vec![];
    for (i, n) in nodes.into_iter().enumerate().filter(|(i, _)| keep[*i]) {
        place[i] = out.len();
        out.push(Node { parent: n.parent.map(|p| place[p]), ..n });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_off_the_screen_goes_unless_a_child_stays() {
        let n = |at, parent| Node { at, parent, ..Default::default() };
        let v = vec![n([0, 0, 400, 2000], None), n([0, 900, 400, 1000], Some(0)), n([0, 795, 400, 895], Some(0)), n([10, 850, 50, 1700], Some(0)), n([10, 10, 50, 50], Some(3)), n([0, 700, 400, 820], Some(1)), n([5, 5, 5, 5], None)];
        let t = on_screen(v, (400.0, 800.0));
        assert_eq!(t.iter().map(|n| (n.at[1], n.parent)).collect::<Vec<_>>(), [(0, None), (900, Some(0)), (850, Some(0)), (10, Some(2)), (700, Some(1))]);
    }
}
