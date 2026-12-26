//! The open files. A command counts the words of a file in a block below the cursor, and another one
//! lists the lines of the file in a view below it.

use std::collections::BTreeMap;

use text_editor_interface::{
    Block, BlockId, BlockMirror, Document, DocumentEvent, DocumentId, DocumentPlace, FromPlugin,
    Line, PictureId, Piece, Place, Strip, ToPlugin, Tone, View, ViewId, edited,
};

const LINES: ViewId = ViewId(1);
const PICTURE: PictureId = PictureId(1);
/// The size of the picture in cells and rows.
const AREA: [u16; 2] = [24, 4];

#[derive(Default)]
struct Followed {
    text: String,
    changes: u32,
    blocks: Vec<Block>,
    mirror: BlockMirror,
}

#[derive(Default)]
pub struct Documents {
    all: BTreeMap<DocumentId, Followed>,
    /// The document of the view.
    listed: Option<DocumentId>,
}

fn line(tone: Tone, text: String) -> Line {
    Line { pieces: vec![Piece { cell: 0, text, tone }], ..Line::default() }
}

/// A picture whose colors go from one to another.
fn picture() -> FromPlugin {
    let (width, height) = (240, 80);
    let part = |at: u32, all: u32| u8::try_from(at * 255 / all).unwrap_or(u8::MAX);
    let pixel = |index| [part(index % width, width), 90, part(index / width, height), 255];
    let pixels = (0..width * height).flat_map(pixel).collect();
    FromPlugin::Picture { picture: PICTURE, width, height, pixels }
}

impl Followed {
    /// Sends the blocks after a change of them or of the text.
    fn update(&mut self, document: DocumentId) -> Option<FromPlugin> {
        self.mirror.update(document, self.changes, self.blocks.clone())
    }

    /// Adds a block below the line with a position.
    fn count(&mut self, position: u32) {
        let [width, height] = AREA;
        let strip = |row| Strip { picture: PICTURE, cell: 0, width, height, row };
        let words = self.text.split_whitespace().count();
        let title = line(Tone::Head, format!("{words} words"));
        let rows = (0..height).map(|row| Line { strip: Some(strip(row)), ..Line::default() });
        let lines = Some([title].into_iter().chain(rows).collect());
        let id = BlockId(1);
        self.blocks = vec![Block { id, position, lines, is_old: false, is_folded: false }];
    }

    /// Lists the lines that are not empty. The item of each one is its position.
    fn lines(&self) -> Vec<Line> {
        let mut position = 0;
        let lines = self.text.split('\n').map(|text| {
            let own = Line { item: Some(position), ..line(Tone::Plain, text.to_owned()) };
            position += text.chars().count() as u64 + 1;
            own
        });
        lines.filter(|line| !line.pieces[0].text.is_empty()).collect()
    }
}

impl Documents {
    pub fn hear(&mut self, message: &ToPlugin) -> Vec<FromPlugin> {
        match message {
            ToPlugin::Document(event) => self.follow(event).into_iter().collect(),
            ToPlugin::RunAt { command, place, .. } => self.run(command, *place),
            ToPlugin::Run { place: Some(Place { item: Some(item), .. }), .. } => {
                let own =
                    self.listed.and_then(|document| Some((document, self.all.get(&document)?)));
                let go = own.map(|(document, own)| FromPlugin::GoIn {
                    document,
                    changes: own.changes,
                    position: u32::try_from(*item).unwrap_or(u32::MAX),
                });
                go.into_iter().collect()
            }
            _ => Vec::new(),
        }
    }

    fn follow(&mut self, event: &DocumentEvent) -> Option<FromPlugin> {
        match event {
            DocumentEvent::Opened(Document { id, text, .. }) => {
                self.all.insert(*id, Followed { text: text.clone(), ..Followed::default() });
                None
            }
            DocumentEvent::Changed { document, edits } => {
                let own = self.all.get_mut(document)?;
                own.text = edited(&own.text, edits);
                own.changes += 1;
                for block in &mut own.blocks {
                    let before = edits.iter().filter(|edit| edit.end <= block.position);
                    let moved = before.fold(block.position, |position, edit| {
                        let added = u32::try_from(edit.text.chars().count()).unwrap_or(u32::MAX);
                        position + added - (edit.end - edit.start)
                    });
                    (block.position, block.is_old) = (moved, true);
                }
                own.update(*document)
            }
            DocumentEvent::Closed { document } => {
                self.all.remove(document);
                None
            }
            DocumentEvent::Saved { .. } | DocumentEvent::Shown { .. } => None,
        }
    }

    fn run(&mut self, command: &str, place: DocumentPlace) -> Vec<FromPlugin> {
        let DocumentPlace { document, position } = place;
        let Some(own) = self.all.get_mut(&document) else { return Vec::new() };
        if command == "fixture-lines" {
            self.listed = Some(document);
            let view = View {
                id: LINES,
                name: "*lines*".into(),
                kind: "lines".into(),
                status: String::new(),
                is_unfinished: false,
                lines: own.lines(),
                input: None,
            };
            return vec![FromPlugin::OpenBelow(view), FromPlugin::Show { view: LINES }];
        }
        own.count(position);
        let state = FromPlugin::DocumentStatus {
            document,
            state: "counted".into(),
            note: format!("{} characters", own.text.chars().count()),
        };
        let reveal = FromPlugin::Reveal { document, block: BlockId(1) };
        [Some(picture()), own.update(document), Some(reveal), Some(state)]
            .into_iter()
            .flatten()
            .collect()
    }
}
