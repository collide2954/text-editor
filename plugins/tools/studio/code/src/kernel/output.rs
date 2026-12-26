use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde_json::Value;
use text_editor_interface::PictureId;

use super::outputs::Outputs;
use super::paper::clean;
use super::table::{Table, tables};

/// The name of the data that `start.py` sends instead of an output that is too large.
const TOO_LARGE: &str = "application/x-too-large";

/// A piece of the output of a cell. A clone shares everything that can be large.
#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    /// Printed text.
    Text {
        text: Arc<str>,
        is_error: bool,
        /// The number of lines that were dropped at the start of a long text.
        lost: usize,
    },
    Fault(Fault),
    /// A displayed value.
    Shown(Shown),
    /// The number of outputs that were left out here, because the run had too many or too large ones.
    LeftOut(usize),
}

/// An error that stopped the code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub name: String,
    pub value: String,
    pub trace: Arc<str>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    /// The value as plain text, if the kernel sent it. It accompanies every form.
    pub text: Arc<str>,
    pub form: Form,
}

impl Shown {
    /// Returns about how many bytes the value needs.
    pub fn weight(&self) -> usize {
        self.text.len() + self.form.weight()
    }
}

/// The best form of a value.
#[derive(Clone, Debug, PartialEq)]
pub enum Form {
    Text,
    Tables(Arc<[Table]>),
    Picture(Picture),
    /// A picture in the format SVG, which a browser draws.
    Drawing(Arc<str>),
    Plot(Plot),
    /// HTML without a table.
    Page(Arc<str>),
    /// The size in bytes of a value that is too large.
    TooLarge(usize),
}

impl Form {
    /// Returns about how many bytes the form needs.
    fn weight(&self) -> usize {
        match self {
            Self::Text | Self::TooLarge(_) => 0,
            Self::Tables(tables) => tables.iter().map(Table::weight).sum(),
            Self::Picture(picture) => picture.bytes.len(),
            Self::Drawing(text) | Self::Page(text) => text.len(),
            Self::Plot(plot) => plot.data.len(),
        }
    }
}

/// A picture in the format PNG or JPEG.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// Is the same for pictures with the same bytes.
    pub id: PictureId,
    pub bytes: Arc<[u8]>,
}

impl Picture {
    pub fn new(bytes: Vec<u8>) -> Self {
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        Self { id: PictureId(hasher.finish()), bytes: bytes.into() }
    }
}

/// A plot that a browser draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plot {
    pub kind: PlotKind,
    /// The plot as JSON.
    pub data: Arc<str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlotKind {
    Plotly,
    VegaLite,
}

/// Returns the outputs of each code cell in a Jupyter notebook.
pub fn notebook(json: &str) -> Result<Vec<Vec<Output>>, String> {
    let notebook: Value = serde_json::from_str(json).map_err(|error| error.to_string())?;
    let cells = notebook["cells"].as_array().ok_or("The notebook does not contain cells")?;
    let outputs = |cell: &Value| {
        let mut outputs = Outputs::default();
        for output in cell["outputs"].as_array().into_iter().flatten() {
            let mut output = output.clone();
            join(&mut output["text"]);
            if let Some(data) = output["data"].as_object_mut() {
                data.values_mut().for_each(join);
            }
            outputs.add(output["output_type"].as_str().unwrap_or_default(), &output);
        }
        outputs.list()
    };
    Ok(cells.iter().filter(|cell| cell["cell_type"] == "code").map(outputs).collect())
}

/// Joins the lines of a string that a notebook stores as a list.
fn join(value: &mut Value) {
    let lines = value.as_array().and_then(|lines| lines.iter().map(Value::as_str).collect());
    if let Some(lines) = lines.map(|lines: Vec<&str>| lines.concat()) {
        *value = lines.into();
    }
}

/// Returns the display ID, with which the code can update a displayed value.
pub fn name(content: &Value) -> Option<String> {
    content["transient"]["display_id"].as_str().map(str::to_owned)
}

/// Chooses the best of the forms in which the kernel sent a value.
pub fn shown(content: &Value) -> Shown {
    let data = &content["data"];
    let word = |name: &str| data[name].as_str();
    let too_large = || usize::try_from(data[TOO_LARGE].as_u64()?).ok().map(Form::TooLarge);
    let form = too_large()
        .or_else(|| plot(data).map(Form::Plot))
        .or_else(|| picture(data))
        .or_else(|| word("text/html").map(page))
        .unwrap_or(Form::Text);
    let text = ["text/markdown", "text/plain", "text/latex"].into_iter().find_map(word);
    let kind = || data.as_object()?.keys().next().cloned();
    let text = match text {
        Some(text) => clean(text),
        None if form == Form::Text => kind().unwrap_or_default(),
        None => String::new(),
    };
    Shown { text: text.into(), form }
}

fn plot(data: &Value) -> Option<Plot> {
    data.as_object()?.iter().find_map(|(name, data)| {
        let kind = match name.as_str() {
            "application/vnd.plotly.v1+json" => PlotKind::Plotly,
            name if name.starts_with("application/vnd.vegalite.v") => PlotKind::VegaLite,
            _ => return None,
        };
        Some(Plot { kind, data: data.to_string().into() })
    })
}

fn picture(data: &Value) -> Option<Form> {
    let bytes = |name: &str| {
        let text: String = data[name].as_str()?.split_ascii_whitespace().collect();
        BASE64_STANDARD.decode(text).ok().filter(|bytes| !bytes.is_empty())
    };
    let picture = bytes("image/png").or_else(|| bytes("image/jpeg"));
    let drawing = || data["image/svg+xml"].as_str().filter(|text| !text.is_empty());
    picture
        .map(|bytes| Form::Picture(Picture::new(bytes)))
        .or_else(|| drawing().map(|text| Form::Drawing(text.into())))
}

fn page(html: &str) -> Form {
    let tables = tables(html);
    if tables.is_empty() { Form::Page(html.into()) } else { Form::Tables(tables.into()) }
}
