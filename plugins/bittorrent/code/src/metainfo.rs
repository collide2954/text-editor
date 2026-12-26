//! Torrent files, and the info dictionary that describes the content of a torrent.

use std::collections::BTreeMap;

use bytes::Bytes;
use frostwire_dht::bencode::{Node, NodeKind, decode_with_limits};
use text_editor_interface::MOST_FOLDER_FILES;
use text_editor_interface::text::{plain_name, short};

use crate::hash::{BLOCK, Hasher, InfoHash, Leaf, PieceHash, root};
use crate::layout::Layout;

/// The largest torrent file in bytes. Most of it is the description with its hashes.
pub const LARGEST_TORRENT: u64 = 8 * 1024 * 1024;
/// The largest description of a torrent in bytes, which the editor can store.
pub const LARGEST_INFO: u32 = 4 * 1024 * 1024 - 1024;
/// The limits for the values in a torrent file.
const DEPTH: usize = 32;
const VALUES: i64 = 600_000;
/// The largest piece in bytes. The client keeps the pieces that arrive in memory.
const LARGEST_PIECE: u32 = 128 * 1024 * 1024;
const SMALLEST_PIECE: u32 = 1024;
/// The maximum number of trackers of a torrent. Each one gets the address of this computer.
const MOST_TRACKERS: usize = 100;

const DAMAGED: &str = "The torrent is damaged";

/// A file in a torrent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// The names of the folders and of the file. Another person has chosen them.
    pub path: Vec<String>,
    pub size: u64,
    /// Whether the file is only padding or a link. The client never writes it.
    pub is_ignored: bool,
}

/// The hashes of all pieces.
#[derive(Clone, PartialEq, Eq)]
enum Hashes {
    V1(Bytes),
    /// The hash of each piece, with the number of leaves in its tree.
    V2(Vec<(Leaf, u32)>),
}

/// The content of a torrent.
#[derive(Clone, PartialEq, Eq)]
pub struct Info {
    /// The dictionary as it was written, which has the hash of the torrent.
    raw: Bytes,
    pub hash: InfoHash,
    /// The name for the file or the folder. Another person has chosen it.
    pub name: String,
    /// Whether the files are in a folder with the name of the torrent.
    pub has_folder: bool,
    /// Whether only the trackers may name peers.
    pub is_private: bool,
    pub files: Vec<File>,
    pub layout: Layout,
    hashes: Hashes,
    /// The hashes of version 2 for files with several pieces, which are not in the dictionary.
    layers: Bytes,
}

impl std::fmt::Debug for Info {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = f.debug_struct("Info");
        debug.field("hash", &self.hash).field("name", &self.name).field("files", &self.files.len());
        debug.finish_non_exhaustive()
    }
}

/// The content of a torrent file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metainfo {
    pub info: Info,
    /// The addresses of the trackers. The client uses one of each group.
    pub trackers: Vec<Vec<String>>,
    /// Nodes of the hash table, as names or addresses with a port.
    pub nodes: Vec<(String, u16)>,
}

impl Metainfo {
    pub fn read(file: &[u8]) -> Result<Self, String> {
        let root = decode(file).map_err(|_| "This is not a torrent file")?;
        let info = root.dict_find_dict(b"info").ok_or("This is not a torrent file")?;
        let raw = Bytes::copy_from_slice(info.data_section());
        let info = Info::with(raw, info, root.dict_find_dict(b"piece layers"))?;
        let mut trackers: Vec<Vec<String>> = Vec::new();
        let list = root.dict_find_list(b"announce-list").into_iter().flat_map(Node::list_iter);
        for group in list {
            trackers.push(group.list_iter().filter_map(text).collect());
        }
        limit_trackers(&mut trackers);
        if trackers.is_empty() {
            trackers.extend(root.dict_find(b"announce").and_then(text).map(|one| vec![one]));
        }
        let nodes = root.dict_find_list(b"nodes").into_iter().flat_map(Node::list_iter);
        let nodes = nodes.filter_map(|node| {
            let port = node.list_int_value_at(1, 0).try_into().ok().filter(|port| *port > 0)?;
            Some((node.list_at(0).and_then(text)?, port))
        });
        Ok(Self { info, trackers, nodes: nodes.take(MOST_TRACKERS).collect() })
    }
}

/// Removes the empty groups, repeated trackers and the ones that are too many.
pub fn limit_trackers(trackers: &mut Vec<Vec<String>>) {
    let mut seen = std::collections::BTreeSet::new();
    for group in trackers.iter_mut() {
        group.retain(|url| seen.len() < MOST_TRACKERS && seen.insert(url.clone()));
    }
    trackers.retain(|group| !group.is_empty());
}

fn decode(bytes: &[u8]) -> Result<Node<'_>, String> {
    let root = decode_with_limits(bytes, DEPTH, VALUES).map_err(|_| DAMAGED)?;
    Some(root).filter(|root| root.kind() == NodeKind::Dict).ok_or_else(|| DAMAGED.into())
}

fn text(node: &Node<'_>) -> Option<String> {
    let bytes = node.string_value();
    (!bytes.is_empty()).then(|| String::from_utf8_lossy(bytes).trim().to_owned())
}

/// Returns a name, which old programs also write in UTF-8 under a second key.
fn name<'a, 'n>(node: &'n Node<'a>, key: &str) -> Option<&'n Node<'a>> {
    node.dict_find(format!("{key}.utf-8").as_bytes()).or_else(|| node.dict_find(key.as_bytes()))
}

fn size(node: &Node<'_>) -> Result<u64, String> {
    let size = node.dict_find_int(b"length").ok_or(DAMAGED)?.int_value();
    size.try_into().map_err(|_| DAMAGED.into())
}

impl Info {
    /// Reads an info dictionary that arrived from peers. The caller has checked its hash.
    pub fn read(raw: Bytes) -> Result<Self, String> {
        let bytes = raw.clone();
        let node = decode(&bytes)?;
        if node.data_section().len() != raw.len() {
            return Err(DAMAGED.into());
        }
        Self::with(raw, &node, None)
    }

    /// Reads the output of [`Info::write`].
    pub fn restore(bytes: &[u8]) -> Result<Self, String> {
        Metainfo::read(bytes).map(|metainfo| metainfo.info)
    }

    /// Returns a torrent file without trackers, which has all hashes.
    pub fn write(&self) -> Vec<u8> {
        let mut file = [b"d4:info", &self.raw[..]].concat();
        if !self.layers.is_empty() {
            file.extend(b"12:piece layers");
            file.extend(&self.layers);
        }
        file.push(b'e');
        file
    }

    /// Returns the dictionary as it was written.
    pub const fn raw(&self) -> &Bytes {
        &self.raw
    }

    fn with(raw: Bytes, node: &Node<'_>, layers: Option<&Node<'_>>) -> Result<Self, String> {
        let check_size = |size: usize| match u64::try_from(size) {
            Ok(size) if size <= LARGEST_INFO.into() => Ok(()),
            size => Err(too_large(size.unwrap_or(u64::MAX))),
        };
        check_size(raw.len())?;
        let piece_length = node.dict_find_int_value(b"piece length", 0);
        let piece_length = u32::try_from(piece_length).map_err(|_| DAMAGED)?;
        if piece_length > LARGEST_PIECE {
            return Err("The pieces of the torrent are too large".into());
        }
        if piece_length < SMALLEST_PIECE {
            return Err(DAMAGED.into());
        }
        let title = name(node, "name").and_then(text).ok_or(DAMAGED)?;
        let is_private = node.dict_find_int_value(b"private", 0) == 1;
        let version = node.dict_find_int_value(b"meta version", 1);
        // A torrent for both versions is one of version 1 here, which has the same content.
        let (files, has_folder, layout, hashes, hash, layers) = match node
            .dict_find_string(b"pieces")
        {
            Some(pieces) => {
                let (files, has_folder) = files_of_v1(node, &title)?;
                let layout = layout(piece_length, &files, false)?;
                let start = pieces.string_offset() - node.data_offset();
                let pieces = raw.slice(start..start + pieces.string_length());
                if pieces.len() as u64 != u64::from(layout.count()) * 20 {
                    return Err(DAMAGED.into());
                }
                let hash = InfoHash::v1(&raw);
                (files, has_folder, layout, Hashes::V1(pieces), hash, Bytes::new())
            }
            None if version == 2 => {
                let own = layers.map_or_default(Node::data_section);
                check_size(raw.len() + own.len())?;
                let tree = node.dict_find_dict(b"file tree").ok_or(DAMAGED)?;
                let mut found = Vec::new();
                files_of_v2(tree, &mut Vec::new(), &mut found)?;
                let (files, roots): (Vec<_>, Vec<_>) = found.into_iter().unzip();
                let is_single = files.len() == 1 && files[0].path == [title.clone()];
                let layout = layout(piece_length, &files, true)?;
                let hashes = hashes_of_v2(&layout, &roots, layers)?;
                let hash = InfoHash::v2(&raw);
                (files, !is_single, layout, Hashes::V2(hashes), hash, Bytes::copy_from_slice(own))
            }
            None if version > 2 => return Err("The torrent needs a newer version".into()),
            None => return Err(DAMAGED.into()),
        };
        if layout.size() == 0 {
            return Err("The torrent is empty".into());
        }
        let name = plain_name(&title);
        Ok(Self { raw, hash, name, has_folder, is_private, files, layout, hashes, layers })
    }

    /// Whether this is the content of a piece.
    pub fn is_correct(&self, piece: u32, content: &[u8]) -> bool {
        self.piece_hash(piece).is_some_and(|hash| {
            let mut hasher = Hasher::new(hash);
            hasher.update(content);
            hasher.is(hash)
        })
    }

    /// Returns the correct hash of a piece.
    pub fn piece_hash(&self, piece: u32) -> Option<PieceHash> {
        let piece = piece as usize;
        match &self.hashes {
            Hashes::V1(hashes) => {
                let hash = hashes.get(piece * 20..piece * 20 + 20)?;
                hash.try_into().ok().map(PieceHash::V1)
            }
            Hashes::V2(hashes) => {
                hashes.get(piece).map(|(hash, leaves)| PieceHash::V2(*hash, *leaves))
            }
        }
    }
}

/// Returns the message for a description that the editor cannot store.
pub fn too_large(size: u64) -> String {
    let largest = short(LARGEST_INFO.into());
    format!("The description of the torrent has {}, but {largest} is the maximum", short(size))
}

fn layout(piece_length: u32, files: &[File], is_aligned: bool) -> Result<Layout, String> {
    let sizes: Vec<_> = files.iter().map(|file| (file.size, !file.is_ignored)).collect();
    Layout::new(piece_length, &sizes, is_aligned).ok_or_else(|| "The torrent is too large".into())
}

/// Returns the files, and whether they are in a folder.
fn files_of_v1(node: &Node<'_>, title: &str) -> Result<(Vec<File>, bool), String> {
    let Some(list) = node.dict_find_list(b"files") else {
        let file = File { path: vec![title.to_owned()], size: size(node)?, is_ignored: false };
        return Ok((vec![file], false));
    };
    if list.list_len() > MOST_FOLDER_FILES {
        return Err("The torrent has too many files".into());
    }
    let mut files = Vec::new();
    for file in list.list_iter() {
        let path = name(file, "path").ok_or(DAMAGED)?;
        let path: Vec<_> = path.list_iter().filter_map(text).collect();
        let attributes = file.dict_find_string_value(b"attr", b"");
        // A link is left out, because its target could be outside of the folder.
        let is_ignored = attributes.contains(&b'p') || attributes.contains(&b'l');
        if path.is_empty() && !is_ignored {
            return Err(DAMAGED.into());
        }
        files.push(File { path, size: size(file)?, is_ignored });
    }
    Ok((files, true))
}

/// Adds the files of a folder, and their hashes. The decoder limits the depth.
fn files_of_v2(
    folder: &Node<'_>,
    path: &mut Vec<String>,
    files: &mut Vec<(File, Leaf)>,
) -> Result<(), String> {
    for (key, value) in folder.dict_iter() {
        if value.kind() != NodeKind::Dict {
            return Err(DAMAGED.into());
        }
        if let Some(name) = text(key) {
            path.push(name);
            files_of_v2(value, path, files)?;
            path.pop();
            continue;
        }
        let size = size(value)?;
        let hash = value.dict_find_string_value(b"pieces root", &[0; 32]);
        let hash = hash.try_into().map_err(|_| DAMAGED)?;
        let is_ignored = value.dict_find_string_value(b"attr", b"").contains(&b'l');
        if path.is_empty() {
            return Err(DAMAGED.into());
        }
        if files.len() >= MOST_FOLDER_FILES {
            return Err("The torrent has too many files".into());
        }
        files.push((File { path: path.clone(), size, is_ignored }, hash));
    }
    Ok(())
}

/// Returns the hash of each piece, and the number of leaves in its tree.
fn hashes_of_v2(
    layout: &Layout,
    roots: &[Leaf],
    layers: Option<&Node<'_>>,
) -> Result<Vec<(Leaf, u32)>, String> {
    let length = layout.piece_length();
    if !length.is_power_of_two() || length < BLOCK {
        return Err(DAMAGED.into());
    }
    let leaves = length / BLOCK;
    // The hash of a piece that is after the end of the file.
    let empty = root(Vec::new(), leaves, [0; 32]);
    // Several files with the same content have the same layer.
    let layers: Option<BTreeMap<_, _>> = layers.map(|layers| {
        layers
            .dict_iter()
            .map(|(root, layer)| (root.string_value(), layer.string_value()))
            .collect()
    });
    let mut hashes = Vec::new();
    for (index, wanted) in roots.iter().enumerate() {
        let pieces = layout.pieces(index);
        match pieces.end - pieces.start {
            0 => {}
            1 => {
                let blocks = layout.piece_size(pieces.start).div_ceil(BLOCK);
                hashes.push((*wanted, blocks.next_power_of_two()));
            }
            count => {
                let layers = layers
                    .as_ref()
                    .ok_or("A link to a torrent of version 2 is not supported yet")?;
                let layer = layers.get(&wanted[..]).copied().unwrap_or_default();
                let (layer, rest) = layer.as_chunks::<32>();
                let has_all = layer.len() as u64 == count.into() && rest.is_empty();
                let tree = || root(layer.to_vec(), count.next_power_of_two(), empty);
                if !has_all || tree() != *wanted {
                    return Err(DAMAGED.into());
                }
                hashes.extend(layer.iter().map(|hash| (*hash, leaves)));
            }
        }
    }
    Ok(hashes)
}
