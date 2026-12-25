use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

pub struct Entry {
    pub path: PathBuf,
    pub depth: usize,
    pub is_dir: bool,
    /// index into `Pending::creates` for a file that does not exist yet
    pub new: Option<usize>,
}

/// Edits typed into the tree, held until they are applied.
#[derive(Clone, Default, PartialEq)]
pub struct Pending {
    renames: BTreeMap<PathBuf, String>,
    deletes: BTreeSet<PathBuf>,
    /// (directory, name); a trailing `/` makes a directory
    creates: Vec<(PathBuf, String)>,
}

impl Pending {
    pub fn is_empty(&self) -> bool {
        self.renames.is_empty() && self.deletes.is_empty() && self.creates.iter().all(|c| c.1.is_empty())
    }

    /// True when applying would move or remove `path`.
    pub fn touches(&self, path: &Path) -> bool {
        self.renames.keys().chain(&self.deletes).any(|p| path.starts_with(p))
    }

    fn deleted(&self, path: &Path) -> bool {
        self.deletes.iter().any(|d| path.starts_with(d))
    }

    /// Where `path` ends up once every rename above it has happened.
    pub fn renamed(&self, path: &Path) -> PathBuf {
        let mut old = PathBuf::new();
        let mut new = PathBuf::new();
        for part in path.components() {
            old.push(part);
            match self.renames.get(&old) {
                Some(name) => new.push(name),
                None => new.push(part),
            }
        }
        new
    }
}

pub struct Naming {
    pub text: String,
    /// byte offset in `text`
    pub cursor: usize,
}

pub struct Tree {
    pub root: PathBuf,
    expanded: HashSet<PathBuf>,
    pub entries: Vec<Entry>,
    pub sel: usize,
    pub scroll: usize,
    pub pending: Pending,
    undo: Vec<Pending>,
    pub naming: Option<Naming>,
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
        let mut t = Tree { root, expanded: HashSet::new(), entries: vec![], sel: 0, scroll: 0, pending: Pending::default(), undo: vec![], naming: None };
        t.rebuild();
        t
    }

    pub fn rebuild(&mut self) {
        self.entries.clear();
        let root = self.root.clone();
        self.walk(&root, 0);
        self.sel = self.sel.min(self.entries.len().saturating_sub(1));
    }

    fn walk(&mut self, dir: &Path, depth: usize) {
        for (path, is_dir) in children(dir) {
            let open = is_dir && self.expanded.contains(&path);
            self.entries.push(Entry { path: path.clone(), depth, is_dir, new: None });
            if open {
                self.walk(&path, depth + 1);
            }
        }
        for (i, (parent, name)) in self.pending.creates.iter().enumerate() {
            if parent == dir {
                self.entries.push(Entry { path: dir.join(name), depth, is_dir: name.ends_with('/'), new: Some(i) });
            }
        }
    }

    /// The name shown for an entry, including an edit not yet applied.
    pub fn name(&self, e: &Entry) -> String {
        match e.new {
            Some(i) => self.pending.creates[i].1.clone(),
            None => match self.pending.renames.get(&e.path) {
                Some(name) => name.clone(),
                None => e.path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            },
        }
    }

    pub fn is_deleted(&self, e: &Entry) -> bool {
        e.new.is_none() && self.pending.deleted(&e.path)
    }

    pub fn is_renamed(&self, e: &Entry) -> bool {
        e.new.is_none() && self.pending.renames.contains_key(&e.path)
    }

    fn remember(&mut self) {
        self.undo.push(self.pending.clone());
    }

    pub fn start_naming(&mut self, at_end: bool) {
        let Some(e) = self.selected() else { return };
        let text = self.name(e);
        let cursor = if at_end { text.len() } else { 0 };
        self.remember();
        self.naming = Some(Naming { text, cursor });
    }

    /// Adds an empty entry inside an open folder, or next to the selection, and names it.
    pub fn create(&mut self) {
        let dir = match self.selected() {
            Some(e) if e.is_dir && e.new.is_none() && self.is_open(&e.path) => e.path.clone(),
            Some(e) => match e.new {
                Some(i) => self.pending.creates[i].0.clone(),
                None => e.path.parent().unwrap_or(&self.root).to_path_buf(),
            },
            None => self.root.clone(),
        };
        self.remember();
        self.pending.creates.push((dir, String::new()));
        let index = self.pending.creates.len() - 1;
        self.rebuild();
        self.sel = self.entries.iter().position(|e| e.new == Some(index)).unwrap_or(self.sel);
        self.naming = Some(Naming { text: String::new(), cursor: 0 });
    }

    /// Stores the typed name. Returns why it was rejected.
    pub fn finish_naming(&mut self) -> Option<&'static str> {
        let text = self.naming.take()?.text;
        let e = self.entries.get(self.sel)?;
        let body = text.strip_suffix('/').unwrap_or(&text);
        let valid = !body.is_empty() && body.split('/').all(|part| !matches!(part.trim(), "" | "." | ".."));
        let (path, new) = (e.path.clone(), e.new);
        let mut problem = None;
        match new {
            Some(i) if valid => self.pending.creates[i].1 = text,
            Some(i) => {
                self.pending.creates.remove(i);
                problem = (!text.is_empty()).then_some("使えない名前です");
            }
            None if valid && !body.contains('/') => {
                if path.file_name().is_some_and(|n| n.to_string_lossy() == body) {
                    self.pending.renames.remove(&path);
                } else {
                    self.pending.renames.insert(path, body.to_string());
                }
            }
            None => problem = Some("名前には / を含められません"),
        }
        if self.undo.last() == Some(&self.pending) {
            self.undo.pop();
        }
        self.rebuild();
        problem
    }

    pub fn delete(&mut self) {
        let Some(e) = self.selected() else { return };
        let (path, new) = (e.path.clone(), e.new);
        self.remember();
        match new {
            Some(i) => {
                self.pending.creates.remove(i);
            }
            None => {
                self.pending.deletes.insert(path);
            }
        }
        self.rebuild();
        self.move_by(1);
    }

    pub fn undo(&mut self) {
        if let Some(previous) = self.undo.pop() {
            self.pending = previous;
            self.rebuild();
        }
    }

    fn relative(&self, p: &Path) -> String {
        p.strip_prefix(&self.root).unwrap_or(p).display().to_string()
    }

    /// One line per change, for the confirmation.
    pub fn summary(&self) -> Vec<String> {
        let p = &self.pending;
        let mut out = vec![];
        for d in &p.deletes {
            let inside = if d.is_dir() { format!("/ (中の {} 件を含む)", count(d)) } else { String::new() };
            out.push(format!("削除  {}{inside}", self.relative(d)));
        }
        for (old, name) in p.renames.iter().filter(|r| !p.deleted(r.0)) {
            out.push(format!("変更  {} → {name}", self.relative(old)));
        }
        for (dir, name) in p.creates.iter().filter(|c| !c.1.is_empty()) {
            out.push(format!("追加  {}", self.relative(&dir.join(name))));
        }
        out
    }

    /// Refuses anything that would overwrite a file, before the first change is made.
    fn check(&self) -> Result<(), String> {
        let p = &self.pending;
        let mut targets = BTreeSet::new();
        let renames = p.renames.iter().filter(|r| !p.deleted(r.0)).map(|(old, name)| (old.with_file_name(name), Some(old)));
        let creates = p.creates.iter().filter(|c| !c.1.is_empty()).map(|(dir, name)| (dir.join(name.trim_end_matches('/')), None));
        for (target, source) in renames.chain(creates) {
            if source.is_none() && p.deleted(target.parent().unwrap_or(&target)) && !p.deletes.contains(&target) {
                return Err(format!("削除するフォルダには追加できません: {}", self.relative(&target)));
            }
            // a case-only rename finds itself on case-insensitive disks
            let own = source.is_some_and(|s| s.to_string_lossy().to_lowercase() == target.to_string_lossy().to_lowercase());
            let freed = p.deletes.contains(&target) || p.renames.contains_key(&target);
            if std::fs::symlink_metadata(&target).is_ok() && !own && !freed {
                return Err(format!("すでに存在します: {}", self.relative(&target)));
            }
            // only the folders move; the name itself is already the new one
            let landed = p.renamed(target.parent().unwrap_or(&target)).join(target.file_name().unwrap_or_default());
            if !targets.insert(landed.to_string_lossy().to_lowercase()) {
                return Err(format!("同じ名前が重複しています: {}", self.relative(&target)));
            }
        }
        Ok(())
    }

    /// Moves deleted entries into `trash`, then renames and creates.
    pub fn apply(&mut self, trash: &Path) -> Result<(), String> {
        self.check()?;
        let result = self.execute(trash);
        // whatever happened, the disk is now the truth
        let pending = std::mem::take(&mut self.pending);
        self.expanded = self.expanded.iter().map(|p| pending.renamed(p)).collect();
        self.undo.clear();
        self.rebuild();
        result
    }

    fn execute(&self, trash: &Path) -> Result<(), String> {
        let p = &self.pending;
        let fail = |what: &Path, e: std::io::Error| format!("{}: {e}", self.relative(what));
        for (i, path) in p.deletes.iter().enumerate() {
            if p.deletes.iter().any(|d| d != path && path.starts_with(d)) {
                continue;
            }
            let slot = trash.join(i.to_string());
            std::fs::create_dir_all(&slot).map_err(|e| fail(&slot, e))?;
            std::fs::rename(path, slot.join(path.file_name().unwrap_or_default())).map_err(|e| fail(path, e))?;
        }
        // deepest first keeps parent paths valid; temporary names let two entries swap
        let mut renames: Vec<_> = p.renames.iter().filter(|r| !p.deleted(r.0)).collect();
        renames.sort_by_key(|r| std::cmp::Reverse(r.0.components().count()));
        for level in renames.chunk_by(|a, b| a.0.components().count() == b.0.components().count()) {
            for (i, (old, _)) in level.iter().enumerate() {
                std::fs::rename(old, old.with_file_name(format!(".tdr-rename-{i}"))).map_err(|e| fail(old, e))?;
            }
            for (i, (old, name)) in level.iter().enumerate() {
                std::fs::rename(old.with_file_name(format!(".tdr-rename-{i}")), old.with_file_name(name)).map_err(|e| fail(old, e))?;
            }
        }
        for (dir, name) in p.creates.iter().filter(|c| !c.1.is_empty()) {
            let target = p.renamed(dir).join(name.trim_end_matches('/'));
            if name.ends_with('/') {
                std::fs::create_dir_all(&target).map_err(|e| fail(&target, e))?;
            } else {
                std::fs::create_dir_all(target.parent().unwrap_or(&target)).map_err(|e| fail(&target, e))?;
                std::fs::File::create_new(&target).map_err(|e| fail(&target, e))?;
            }
        }
        Ok(())
    }

    pub fn selected(&self) -> Option<&Entry> {
        self.entries.get(self.sel)
    }

    pub fn is_open(&self, p: &Path) -> bool {
        self.expanded.contains(p)
    }

    pub fn set_expanded(&mut self, open: bool) {
        let Some(e) = self.selected() else { return };
        if !e.is_dir || e.new.is_some() {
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

/// Every file and folder below `dir`, hidden ones included.
fn count(dir: &Path) -> usize {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries.map(|e| 1 + if e.file_type().is_ok_and(|t| t.is_dir()) { count(&e.path()) } else { 0 }).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(t: &mut Tree, from: &str, to: &str) {
        t.sel = t.entries.iter().position(|e| t.name(e) == from).unwrap();
        t.start_naming(true);
        t.naming.as_mut().unwrap().text = to.into();
        assert_eq!(t.finish_naming(), None);
    }

    #[test]
    fn edits_apply_together_and_never_overwrite() {
        let root = std::env::temp_dir().join(format!("tdr-tree-{}", std::process::id()));
        let trash = root.with_extension("trash");
        std::fs::create_dir_all(root.join("d")).unwrap();
        for (f, body) in [("a.md", "A"), ("b.md", "B"), ("c.md", "C"), ("d/x.md", "X")] {
            std::fs::write(root.join(f), body).unwrap();
        }
        let mut t = Tree::new(root.clone());
        t.sel = 0;
        t.set_expanded(true);
        name(&mut t, "a.md", "c.md");
        assert!(t.apply(&trash).is_err());
        assert_eq!(std::fs::read_to_string(root.join("c.md")).unwrap(), "C");
        name(&mut t, "b.md", "a.md");
        name(&mut t, "x.md", "y.md");
        name(&mut t, "d", "e");
        t.sel = t.entries.iter().position(|e| t.name(e) == "c.md" && !t.is_renamed(e)).unwrap();
        t.delete();
        t.sel = 0;
        t.create();
        t.naming.as_mut().unwrap().text = "new.md".into();
        t.finish_naming();
        t.apply(&trash).unwrap();
        let read = |f: &str| std::fs::read_to_string(root.join(f)).unwrap();
        assert_eq!((read("c.md"), read("a.md"), read("e/y.md"), read("e/new.md")), ("A".into(), "B".into(), "X".into(), String::new()));
        assert!(!root.join("b.md").exists() && !root.join("d").exists());
        assert!(t.pending.is_empty() && count(&trash) > 0);
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(trash).unwrap();
    }
}
