use super::Reference;

/// A field of a reference. The order is the one in the list of all fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Field {
    Author,
    Year,
    Title,
    /// The journal, or the title of the book, conference or series that contains the work.
    Journal,
    /// The persons for the title in [`Field::Journal`], usually its editors.
    Editor,
    Volume,
    Number,
    Pages,
    Section,
    Edition,
    Date,
    WorkType,
    Publisher,
    Place,
    SeriesTitle,
    SeriesEditor,
    Volumes,
    Doi,
    Isbn,
    Url,
    Abstract,
    Keywords,
    Notes,
    ResearchNotes,
    Label,
    ShortTitle,
    AlternateTitle,
    TranslatedTitle,
    TranslatedAuthor,
    OtherAuthor,
    OriginalPublication,
    ReprintEdition,
    ReviewedItem,
    Caption,
    Address,
    AccessionNumber,
    CallNumber,
    Database,
    Provider,
    Language,
    AccessDate,
    Custom1,
    Custom2,
    Custom3,
    Custom4,
    Custom5,
    Custom6,
    Custom7,
}

/// The name of a field for the user, its column in the database, its element in the XML file with the
/// element around it if it matters, and its tags in an RIS file.
type Row = (Field, &'static str, &'static str, &'static str, &'static str);

#[rustfmt::skip]
const TABLE: [Row; 48] = [
    (Field::Author, "Author", "author", "authors/author", "AU A1"),
    (Field::Year, "Year", "year", "year", "PY Y1"),
    (Field::Title, "Title", "title", "titles/title", "TI T1"),
    (Field::Journal, "Secondary title", "secondary_title", "titles/secondary-title", "T2 JO JF BT"),
    (Field::Editor, "Secondary author", "secondary_author", "secondary-authors/author", "A2 ED"),
    (Field::Volume, "Volume", "volume", "volume", "VL"),
    (Field::Number, "Number", "number", "number", "IS"),
    (Field::Pages, "Pages", "pages", "pages", "SP"),
    (Field::Section, "Section", "section", "section", "SE"),
    (Field::Edition, "Edition", "edition", "edition", "ET"),
    (Field::Date, "Date", "date", "pub-dates/date", "DA"),
    (Field::WorkType, "Type of work", "type_of_work", "work-type", "M3"),
    (Field::Publisher, "Publisher", "publisher", "publisher", "PB"),
    (Field::Place, "Place", "place_published", "pub-location", "CY"),
    (Field::SeriesTitle, "Series title", "tertiary_title", "titles/tertiary-title", "T3"),
    (Field::SeriesEditor, "Series editor", "tertiary_author", "tertiary-authors/author", "A3"),
    (Field::Volumes, "Number of volumes", "number_of_volumes", "num-vols", "NV"),
    (Field::Doi, "DOI", "electronic_resource_number", "electronic-resource-num", "DO"),
    (Field::Isbn, "ISBN or ISSN", "isbn", "isbn", "SN"),
    (Field::Url, "URL", "url", "related-urls/url", "UR"),
    (Field::Abstract, "Abstract", "abstract", "abstract", "AB N2"),
    (Field::Keywords, "Keywords", "keywords", "keywords/keyword", "KW"),
    (Field::Notes, "Notes", "notes", "notes", "N1"),
    (Field::ResearchNotes, "Research notes", "research_notes", "research-notes", "RN"),
    (Field::Label, "Label", "label", "label", "LB"),
    (Field::ShortTitle, "Short title", "short_title", "titles/short-title", "ST"),
    (Field::AlternateTitle, "Alternate title", "alternate_title", "titles/alt-title", "J2 JA"),
    (Field::TranslatedTitle, "Translated title", "translated_title", "titles/translated-title", "TT"),
    (Field::TranslatedAuthor, "Translated author", "translated_author", "translated-authors/author", "TA"),
    (Field::OtherAuthor, "Subsidiary author", "subsidiary_author", "subsidiary-authors/author", "A4"),
    (Field::OriginalPublication, "Original publication", "original_publication", "orig-pub", "OP"),
    (Field::ReprintEdition, "Reprint edition", "reprint_edition", "reprint-edition", "RP"),
    (Field::ReviewedItem, "Reviewed item", "reviewed_item", "reviewed-item", "RI"),
    (Field::Caption, "Caption", "caption", "caption", "CA"),
    (Field::Address, "Author address", "author_address", "auth-address", "AD"),
    (Field::AccessionNumber, "Accession number", "accession_number", "accession-num", "AN"),
    (Field::CallNumber, "Call number", "call_number", "call-num", "CN"),
    (Field::Database, "Name of database", "name_of_database", "remote-database-name", "DB"),
    (Field::Provider, "Database provider", "database_provider", "remote-database-provider", "DP"),
    (Field::Language, "Language", "language", "language", "LA"),
    (Field::AccessDate, "Access date", "access_date", "access-date", "Y2"),
    (Field::Custom1, "Custom 1", "custom_1", "custom1", "C1"),
    (Field::Custom2, "Custom 2", "custom_2", "custom2", "C2"),
    (Field::Custom3, "Custom 3", "custom_3", "custom3", "C3"),
    (Field::Custom4, "Custom 4", "custom_4", "custom4", "C4"),
    (Field::Custom5, "Custom 5", "custom_5", "custom5", "C5"),
    (Field::Custom6, "Custom 6", "custom_6", "custom6", "C6"),
    (Field::Custom7, "Custom 7", "custom_7", "custom7", "C7"),
];

impl Field {
    /// Returns the name for the user. Some names depend on the type of the reference.
    pub fn label(self, reference: &Reference) -> &'static str {
        match (self, &*reference.kind) {
            (Self::Journal, kind) if kind.ends_with("Article") => "Journal",
            (Self::Journal, "Book Section" | "Electronic Book Section") => "Book title",
            (Self::Journal, kind) if kind.starts_with("Conference") => "Conference",
            (Self::Journal, "Book" | "Edited Book" | "Electronic Book") => "Series title",
            (Self::Editor, "Book Section" | "Electronic Book Section")
            | (Self::Author, "Edited Book") => "Editor",
            (Self::Editor, kind) if kind.starts_with("Conference") => "Editor",
            (Self::Editor, "Book") => "Series editor",
            (Self::Publisher, "Thesis") => "University",
            (Self::Publisher, "Report") => "Institution",
            (Self::Number, kind) if kind.ends_with("Article") => "Issue",
            _ => self.row().map_or("", |row| row.1),
        }
    }

    fn row(self) -> Option<&'static Row> {
        TABLE.iter().find(|row| row.0 == self)
    }

    /// Returns all fields with their columns in the database.
    pub(super) fn columns() -> impl Iterator<Item = (Self, &'static str)> {
        TABLE.iter().map(|row| (row.0, row.2))
    }

    /// Returns the field of an element in an XML file.
    pub(super) fn of_element(parent: &str, name: &str) -> Option<Self> {
        let is_own = |own: &str| match own.split_once('/') {
            Some(own) => own == (parent, name),
            None => own == name,
        };
        TABLE.iter().find(|row| is_own(row.3)).map(|row| row.0)
    }

    /// Returns the field of a tag in an RIS file.
    pub(super) fn of_tag(tag: &str) -> Option<Self> {
        TABLE.iter().find(|row| row.4.split(' ').any(|own| own == tag)).map(|row| row.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_has_each_field_once_and_in_order() {
        assert!(TABLE.is_sorted_by(|one, other| one.0 < other.0));
        for part in [|row: &Row| row.2, |row: &Row| row.3] {
            let mut names: Vec<_> = TABLE.iter().map(part).collect();
            names.sort_unstable();
            names.dedup();
            assert_eq!(names.len(), TABLE.len());
        }
        let mut tags: Vec<_> = TABLE.iter().flat_map(|row| row.4.split(' ')).collect();
        let count = tags.len();
        tags.sort_unstable();
        tags.dedup();
        assert_eq!(tags.len(), count);
    }

    #[test]
    fn a_name_depends_on_the_type() {
        let label = |kind: &str, field: Field| {
            field.label(&Reference { kind: kind.into(), ..Reference::default() })
        };
        assert_eq!(label("Journal Article", Field::Journal), "Journal");
        assert_eq!(label("Book Section", Field::Journal), "Book title");
        assert_eq!(label("Thesis", Field::Publisher), "University");
        assert_eq!(label("Map", Field::Journal), "Secondary title");
    }
}
