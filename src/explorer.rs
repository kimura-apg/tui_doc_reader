use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub struct Entry {
    pub path: PathBuf,
    pub depth: usize,
    pub is_dir: bool,
}

pub struct Tree {
    pub root: PathBuf,
    expanded: HashSet<PathBuf>,
    pub entries: Vec<Entry>,
    pub sel: usize,
    pub scroll: usize,
}

pub fn is_doc(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref(), Some("md" | "markdown" | "adoc" | "asciidoc" | "asc"))
}

fn children(dir: &Path) -> Vec<(PathBuf, bool)> {
    let mut v: Vec<(PathBuf, bool)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let dir = p.is_dir();
            let keep = if dir { !name.starts_with('.') && name != "target" && name != "node_modules" } else { is_doc(&p) };
            keep.then_some((p, dir))
        })
        .collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.file_name().cmp(&b.0.file_name())));
    v
}

impl Tree {
    pub fn new(root: PathBuf) -> Self {
        let mut t = Tree { root, expanded: HashSet::new(), entries: vec![], sel: 0, scroll: 0 };
        t.rebuild();
        t
    }

    fn rebuild(&mut self) {
        self.entries.clear();
        let root = self.root.clone();
        self.walk(&root, 0);
        self.sel = self.sel.min(self.entries.len().saturating_sub(1));
    }

    fn walk(&mut self, dir: &Path, depth: usize) {
        for (path, is_dir) in children(dir) {
            let open = is_dir && self.expanded.contains(&path);
            self.entries.push(Entry { path: path.clone(), depth, is_dir });
            if open {
                self.walk(&path, depth + 1);
            }
        }
    }

    pub fn selected(&self) -> Option<&Entry> {
        self.entries.get(self.sel)
    }

    pub fn is_open(&self, p: &Path) -> bool {
        self.expanded.contains(p)
    }

    pub fn set_expanded(&mut self, open: bool) {
        let Some(e) = self.selected() else { return };
        if !e.is_dir {
            return;
        }
        let p = e.path.clone();
        if open {
            self.expanded.insert(p);
        } else {
            self.expanded.remove(&p);
        }
        self.rebuild();
    }

    pub fn toggle(&mut self) {
        if let Some(e) = self.selected() {
            let open = !self.is_open(&e.path.clone());
            self.set_expanded(open);
        }
    }

    pub fn move_by(&mut self, d: isize) {
        self.sel = (self.sel as isize + d).clamp(0, self.entries.len().saturating_sub(1) as isize) as usize;
    }

    pub fn select_parent(&mut self) {
        let Some(e) = self.selected() else { return };
        let parent = e.path.parent().map(Path::to_path_buf);
        if let Some(i) = parent.and_then(|p| self.entries.iter().position(|x| x.path == p)) {
            self.sel = i;
        }
    }

    pub fn reveal(&mut self, path: &Path) {
        let Ok(rel) = path.strip_prefix(&self.root) else { return };
        let mut acc = self.root.clone();
        let comps: Vec<_> = rel.components().collect();
        for c in comps.iter().take(comps.len().saturating_sub(1)) {
            acc.push(c);
            self.expanded.insert(acc.clone());
        }
        self.rebuild();
        if let Some(i) = self.entries.iter().position(|e| e.path == path) {
            self.sel = i;
        }
    }

    pub fn keep_visible(&mut self, height: usize) {
        if self.sel < self.scroll {
            self.scroll = self.sel;
        } else if height > 0 && self.sel >= self.scroll + height {
            self.scroll = self.sel + 1 - height;
        }
    }
}
