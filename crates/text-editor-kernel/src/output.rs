use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde_json::Value;

use crate::message::Message;
use crate::paper::{Paper, clean};
use crate::table::{Table, tables};

/// One piece of what a cell gave.
#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    /// What the code printed.
    Text {
        text: String,
        is_error: bool,
        /// How many lines are left out at the start, because the text is very long.
        lost: usize,
    },
    Fault(Fault),
    /// A value, or something that the code showed.
    Shown(Shown),
}

/// An error that stopped the code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub name: String,
    pub value: String,
    pub trace: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    /// The value as plain text. It is there with each form, if the kernel sent it.
    pub text: String,
    pub form: Form,
}

/// The best form of a value.
#[derive(Clone, Debug, PartialEq)]
pub enum Form {
    Text,
    Tables(Vec<Table>),
    Picture(Picture),
    Plot(Plot),
    /// HTML that has no table.
    Page(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub kind: PictureKind,
    pub bytes: Vec<u8>,
    /// The width and the height at which the picture is meant to be shown, if the kernel says so.
    pub size: Option<(u32, u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureKind {
    Png,
    Jpeg,
    Svg,
}

/// A plot that a browser draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plot {
    pub kind: PlotKind,
    /// The plot as JSON.
    pub data: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlotKind {
    Plotly,
    VegaLite,
}

/// Collects what one run of a cell gives.
#[derive(Clone, Debug, Default)]
pub struct Outputs {
    list: Vec<Kept>,
    /// The next output takes the place of all others.
    is_replaced: bool,
}

#[derive(Clone, Debug)]
enum Kept {
    Text { paper: Paper, is_error: bool },
    Fault(Fault),
    Shown { shown: Shown, name: Option<String> },
}

impl Outputs {
    /// Takes a message of the run, and returns whether the outputs are different now.
    pub fn hear(&mut self, message: &Message) -> bool {
        let content = &message.content;
        let word = |name: &str| content[name].as_str().unwrap_or_default();
        match message.kind.as_str() {
            "stream" => {
                let (text, is_error) = (word("text"), word("name") == "stderr");
                if text.is_empty() {
                    return false;
                }
                self.replace();
                self.print(text, is_error);
            }
            "error" => {
                let lines = content["traceback"].as_array().into_iter().flatten();
                let lines: Vec<&str> = lines.filter_map(Value::as_str).collect();
                let (name, value) = (word("ename").to_owned(), clean(word("evalue")));
                self.replace();
                self.list.push(Kept::Fault(Fault { name, value, trace: clean(&lines.join("\n")) }));
            }
            "display_data" | "execute_result" => {
                let kept = Kept::Shown { shown: shown(content), name: name(content) };
                self.replace();
                self.list.push(kept);
            }
            "update_display_data" => return self.update(content),
            "clear_output" if content["wait"] == true => {
                self.is_replaced = true;
                return false;
            }
            "clear_output" => {
                self.is_replaced = false;
                return !std::mem::take(&mut self.list).is_empty();
            }
            _ => return false,
        }
        true
    }

    pub fn list(&self) -> Vec<Output> {
        let output = |kept: &Kept| match kept {
            Kept::Text { paper, is_error } => {
                Output::Text { text: paper.text(), is_error: *is_error, lost: paper.lost() }
            }
            Kept::Fault(fault) => Output::Fault(fault.clone()),
            Kept::Shown { shown, .. } => Output::Shown(shown.clone()),
        };
        self.list.iter().map(output).collect()
    }

    fn replace(&mut self) {
        if std::mem::take(&mut self.is_replaced) {
            self.list.clear();
        }
    }

    fn print(&mut self, text: &str, is_error: bool) {
        if let Some(Kept::Text { paper, is_error: last }) = self.list.last_mut()
            && *last == is_error
        {
            paper.write(text);
        } else {
            let mut paper = Paper::default();
            paper.write(text);
            self.list.push(Kept::Text { paper, is_error });
        }
    }

    /// Changes each value that the code showed under the same name.
    fn update(&mut self, content: &Value) -> bool {
        let (new, changed) = (shown(content), name(content));
        let mut is_changed = false;
        for kept in &mut self.list {
            if let Kept::Shown { shown, name } = kept
                && name.is_some()
                && *name == changed
            {
                shown.clone_from(&new);
                is_changed = true;
            }
        }
        is_changed
    }
}

/// The name under which the code can change a value that it showed.
fn name(content: &Value) -> Option<String> {
    content["transient"]["display_id"].as_str().map(str::to_owned)
}

/// Takes the best of the forms in which the kernel sent a value.
fn shown(content: &Value) -> Shown {
    let data = &content["data"];
    let word = |name: &str| data[name].as_str();
    let text = ["text/markdown", "text/plain", "text/latex"].into_iter().find_map(word);
    let form = plot(data)
        .map(Form::Plot)
        .or_else(|| picture(data, &content["metadata"]).map(Form::Picture))
        .or_else(|| word("text/html").map(page))
        .unwrap_or(Form::Text);
    let kind = || data.as_object()?.keys().next().cloned();
    let text = match text {
        Some(text) => clean(text),
        None if form == Form::Text => kind().unwrap_or_default(),
        None => String::new(),
    };
    Shown { text, form }
}

fn plot(data: &Value) -> Option<Plot> {
    data.as_object()?.iter().find_map(|(name, data)| {
        let kind = match name.as_str() {
            "application/vnd.plotly.v1+json" => PlotKind::Plotly,
            name if name.starts_with("application/vnd.vegalite.v") => PlotKind::VegaLite,
            _ => return None,
        };
        Some(Plot { kind, data: data.to_string() })
    })
}

fn picture(data: &Value, metadata: &Value) -> Option<Picture> {
    let kinds = [
        ("image/svg+xml", PictureKind::Svg),
        ("image/png", PictureKind::Png),
        ("image/jpeg", PictureKind::Jpeg),
    ];
    kinds.into_iter().find_map(|(name, kind)| {
        let text = data[name].as_str()?;
        let bytes = if kind == PictureKind::Svg {
            text.as_bytes().to_vec()
        } else {
            let text: String = text.split_ascii_whitespace().collect();
            BASE64_STANDARD.decode(text).ok()?
        };
        let pixels = |side| u32::try_from(metadata[name][side].as_u64()?).ok();
        let size = pixels("width").zip(pixels("height"));
        (!bytes.is_empty()).then_some(Picture { kind, bytes, size })
    })
}

fn page(html: &str) -> Form {
    let tables = tables(html);
    if tables.is_empty() { Form::Page(html.to_owned()) } else { Form::Tables(tables) }
}
