//! The folders worth opening on a volume, read from its MFT.
//!
//! A search of a whole disk opens every folder to learn that most hold nothing it looks for. The MFT knows
//! beforehand: [`volume_waypoints`](crate::volume_waypoints) reads the table once, asks an [`Interest`] about every
//! name, and keeps the folders that hold a wanted file, the folders with a wanted name, and the folders on the way to
//! them from the root. A walker that opens only those meets every wanted file the table knew of. The names are asked
//! about and dropped: what stays is the key of each kept folder.

use crate::Node;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use xiox_model::path_key;

/// What a search looks for, said by name alone: the table is read with no path to show.
pub trait Interest {
    /// A file with this name is wanted, wherever it is.
    fn file(&self, name: &str) -> bool;
    /// What is below a folder with this name is wanted, whatever it is called.
    fn folder(&self, name: &str) -> bool;
}

/// The folders of one volume that a search has to open; every other folder leads to nothing it wants.
#[derive(Debug, Default)]
pub struct Waypoints {
    keys: HashSet<Box<str>>,
    folders: usize,
}

/// How far the climb from a folder to the root has got.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Unseen,
    Climbing,
    Kept,
    /// Not reachable from the root by opening plain folders: an orphan, a cycle, or behind a junction.
    Lost,
}

impl Waypoints {
    /// The waypoints of the volume `nodes` describe (`nodes[0]` is its root, at `volume_root`): `holders` are the
    /// folders that hold a wanted file, and `interest` is asked the name of every folder.
    pub fn from_nodes(volume_root: &str, nodes: &[Node], holders: &[u32], interest: &dyn Interest) -> Waypoints {
        let mut out = Waypoints { keys: HashSet::new(), folders: nodes.iter().skip(1).filter(|node| node.is_dir).count() };
        if nodes.is_empty() {
            return out;
        }
        let mut way = vec![Way::Unseen; nodes.len()];
        way[0] = Way::Kept;
        let named = (1..nodes.len()).filter(|&i| nodes[i].is_dir && nodes[i].name.as_deref().is_some_and(|name| interest.folder(name)));
        let mut climb = Vec::new();
        for seed in holders.iter().map(|&holder| holder as usize).filter(|&holder| holder < nodes.len()).chain(named) {
            let mut at = seed;
            let end = loop {
                match way[at] {
                    Way::Unseen => {
                        let node = &nodes[at];
                        let parent = node.parent as usize;
                        if !node.is_dir || node.reparse || node.name.is_none() || parent >= nodes.len() {
                            break Way::Lost;
                        }
                        way[at] = Way::Climbing;
                        climb.push(at);
                        at = parent;
                    }
                    Way::Climbing => break Way::Lost,
                    end => break end,
                }
            };
            for at in climb.drain(..) {
                way[at] = end;
            }
        }

        // Keys as `DiskIndex` builds them: the key of the parent, `\`, the lowercase name.
        let mut keys: HashMap<usize, Box<str>> = HashMap::new();
        keys.insert(0, path_key(Path::new(volume_root)).into_boxed_str());
        for kept in (1..nodes.len()).filter(|&i| way[i] == Way::Kept) {
            let mut at = kept;
            while !keys.contains_key(&at) {
                climb.push(at);
                at = nodes[at].parent as usize;
            }
            for at in climb.drain(..).rev() {
                let parent = &keys[&(nodes[at].parent as usize)];
                let name = nodes[at].name.as_deref().unwrap_or_default().to_lowercase();
                let mut key = String::with_capacity(parent.len() + 1 + name.len());
                key.push_str(parent);
                if !key.ends_with('\\') {
                    key.push('\\');
                }
                key.push_str(&name);
                keys.insert(at, key.into_boxed_str());
            }
        }
        keys.remove(&0);
        out.keys = keys.into_values().collect();
        out
    }

    /// Whether `dir` holds something wanted, directly or further down. A folder made after the table was read is
    /// not known and answers no.
    pub fn contains(&self, dir: &Path) -> bool {
        self.keys.contains(path_key(dir).as_str())
    }

    /// How many folders are kept.
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// How many folders the volume has, kept or not.
    pub fn folders(&self) -> usize {
        self.folders
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files named `*.log` and folders named `cache`.
    struct Logs;

    impl Interest for Logs {
        fn file(&self, name: &str) -> bool {
            name.to_ascii_lowercase().ends_with(".log")
        }
        fn folder(&self, name: &str) -> bool {
            name.eq_ignore_ascii_case("cache")
        }
    }

    fn dir(parent: u32, name: &str) -> Node {
        Node { parent, is_dir: true, reparse: false, name: Some(name.into()), size: 0, alloc: 0 }
    }

    fn kept(nodes: &[Node], holders: &[u32]) -> Vec<String> {
        let ways = Waypoints::from_nodes(r"X:\", nodes, holders, &Logs);
        let mut keys: Vec<String> = ways.keys.iter().map(|key| key.to_string()).collect();
        keys.sort();
        keys
    }

    // 0 X:\  1 Users  2 Me (in 1)  3 App (in 2)  4 Docs (in 2)  5 Cache (in 3)  6 deep (in 5)  7 Tools (in 0)
    fn volume() -> Vec<Node> {
        vec![dir(0, ""), dir(0, "Users"), dir(1, "Me"), dir(2, "App"), dir(2, "Docs"), dir(3, "Cache"), dir(5, "deep"), dir(0, "Tools")]
    }

    #[test]
    fn a_holder_and_a_named_folder_are_kept_with_the_way_to_them() {
        for (holders, expected) in [
            // Only the folder named `cache` and the way to it: what is below it is the walker's, with no question asked.
            (&[][..], vec![r"x:\users", r"x:\users\me", r"x:\users\me\app", r"x:\users\me\app\cache"]),
            (&[4][..], vec![r"x:\users", r"x:\users\me", r"x:\users\me\app", r"x:\users\me\app\cache", r"x:\users\me\docs"]),
            (&[7, 7, 0][..], vec![r"x:\tools", r"x:\users", r"x:\users\me", r"x:\users\me\app", r"x:\users\me\app\cache"]),
        ] {
            assert_eq!(kept(&volume(), holders), expected, "{holders:?}");
        }
    }

    #[test]
    fn the_answers_are_by_path_whatever_its_case() {
        let ways = Waypoints::from_nodes(r"X:\", &volume(), &[4], &Logs);
        assert!(ways.contains(Path::new(r"X:\Users\Me\Docs")));
        assert!(ways.contains(Path::new(r"x:\USERS\me")));
        assert!(!ways.contains(Path::new(r"X:\Tools")));
        assert!(!ways.contains(Path::new(r"X:\Users\Me\App\Cache\deep")), "inside a wanted folder nothing is asked");
        assert!(!ways.contains(Path::new(r"X:\Users\Me\New")), "made after the table was read");
        assert_eq!((ways.len(), ways.folders()), (5, 7));
        assert!(!ways.is_empty());
    }

    #[test]
    fn what_cannot_be_reached_by_opening_plain_folders_is_left_out() {
        // 8 a junction in Tools with a holder below it; 9 and 10 point at each other; 11 hangs from a missing
        // parent; 12 is a file given as a holder.
        let mut nodes = volume();
        nodes.push(Node { reparse: true, ..dir(7, "link") });
        nodes.push(dir(10, "a"));
        nodes.push(dir(9, "b"));
        nodes.push(dir(99, "orphan"));
        nodes.push(Node { parent: 7, is_dir: false, reparse: false, name: None, size: 1, alloc: 1 });
        let below_link = nodes.len() as u32;
        nodes.push(dir(8, "inside"));
        let before = kept(&volume(), &[]);
        assert_eq!(kept(&nodes, &[below_link, 9, 10, 11, 12, 500]), before);
    }

    #[test]
    fn an_empty_table_keeps_nothing() {
        let ways = Waypoints::from_nodes(r"X:\", &[], &[], &Logs);
        assert!(ways.is_empty());
        assert_eq!(ways.folders(), 0);
    }
}
