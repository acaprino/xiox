//! Boundaries used for the scan, for recorded installs and again just before removal.
use crate::paths::{is_inside, last_name, norm};
use crate::{Kind, Leftover, Program, names};
use std::collections::HashSet;

/// An install directory protects its descendants and any parent that would take it too.
/// A publisher may have many distinct apps. Keep their common container, while allowing
/// the selected application's own subfolder.
pub struct Shared {
    installs: Vec<String>,
    names: HashSet<String>,
    publishers: HashSet<String>,
}

impl Shared {
    pub fn new(installed: &[Program], target: Option<&Program>) -> Self {
        let mut installs = Vec::new();
        let mut names = HashSet::new();
        let mut publishers = HashSet::new();
        let id = target.map(Program::id);
        // A log may contain the newly created publisher container above the actual app.
        // Never allow that entry to swallow its children in the review.
        let publisher = target.and_then(|p| names::publisher_folder(&p.publisher));
        if let Some(company) = publisher
            && target
                .is_some_and(|p| !names::without_version(&p.name).eq_ignore_ascii_case(&company))
        {
            publishers.insert(company.to_lowercase());
        }
        for p in installed {
            if id
                .as_ref()
                .is_some_and(|id| id.eq_ignore_ascii_case(&p.id()))
            {
                continue;
            }
            if let Some(dir) = p.folder() {
                installs.push(norm(&dir));
            }
            for n in p.search_names() {
                names.insert(n.to_lowercase());
                names.insert(format!(".{}", n.to_lowercase().replace(' ', "")));
            }
            if let Some(n) = names::publisher_folder(&p.publisher) {
                publishers.insert(n.to_lowercase());
                publishers.insert(format!(".{}", n.to_lowercase().replace(' ', "")));
            }
        }
        Self {
            installs,
            names,
            publishers,
        }
    }

    pub fn protects(&self, item: &Leftover) -> bool {
        let path = norm(&item.path);
        let name = last_name(&path);
        match item.kind {
            Kind::File | Kind::Folder => {
                self.installs
                    .iter()
                    .any(|root| is_inside(&path, root) || is_inside(root, &path))
                    || (item.kind == Kind::Folder
                        && (self.publishers.contains(name)
                            || names::protected(name)
                            || self.names.contains(name)))
                    || (item.logged && path.split('\\').any(|n| self.names.contains(n)))
            }
            Kind::RegKey => self.names.contains(name) || self.publishers.contains(name),
            _ => false,
        }
    }
}
