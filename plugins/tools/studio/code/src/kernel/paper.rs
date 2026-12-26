/// Number of bytes of printed text that are kept. The buffer can have twice as many.
const LIMIT: usize = 256 * 1024;

/// Printed text after its control characters, as in a terminal without colors.
#[derive(Clone, Debug, Default)]
pub struct Paper {
    /// The finished lines.
    done: String,
    line: Vec<char>,
    column: usize,
    control: Control,
    /// The number of lines that were dropped at the start.
    lost: usize,
}

/// The part of a control sequence that was read last. A chunk of text can end inside one.
#[derive(Clone, Debug, Default)]
enum Control {
    #[default]
    None,
    Start,
    /// The numbers of a sequence such as `ESC [ 3 1 m`.
    Numbers(String),
    /// The name of a character set, which is one letter.
    Set,
    /// A title or the address of a link, up to a bell or `ESC \`.
    Words,
    WordsEnd,
}

impl Paper {
    pub fn write(&mut self, text: &str) {
        for letter in text.chars() {
            self.control = match std::mem::take(&mut self.control) {
                Control::None if letter == '\u{1b}' => Control::Start,
                Control::None => {
                    self.put(letter);
                    Control::None
                }
                Control::Start => match letter {
                    '[' => Control::Numbers(String::new()),
                    ']' | 'P' | 'X' | '^' | '_' => Control::Words,
                    '(' | ')' | '*' | '+' | '#' | '%' => Control::Set,
                    _ => Control::None,
                },
                Control::Numbers(mut numbers) => match letter {
                    ' '..='?' => {
                        numbers.push(letter);
                        Control::Numbers(numbers)
                    }
                    'K' => {
                        self.erase(&numbers);
                        Control::None
                    }
                    '\n' => {
                        self.put(letter);
                        Control::None
                    }
                    _ => Control::None,
                },
                Control::Words => match letter {
                    '\u{7}' => Control::None,
                    '\u{1b}' => Control::WordsEnd,
                    // A sequence without an end must not hide the text after it.
                    '\n' => {
                        self.put(letter);
                        Control::None
                    }
                    _ => Control::Words,
                },
                Control::Set | Control::WordsEnd => Control::None,
            };
        }
    }

    pub fn text(&self) -> String {
        self.done.chars().chain(self.line.iter().copied()).collect()
    }

    /// Returns about how many bytes the paper and its text need.
    pub const fn weight(&self) -> usize {
        2 * self.done.len() + size_of::<char>() * self.line.len()
    }

    pub const fn lost(&self) -> usize {
        self.lost
    }

    fn put(&mut self, letter: char) {
        match letter {
            '\n' => {
                self.finish();
                self.done.push('\n');
            }
            '\r' => self.column = 0,
            '\u{8}' => self.column = self.column.saturating_sub(1),
            letter if letter.is_control() && letter != '\t' => {}
            letter => {
                if self.column >= self.line.len() {
                    self.line.resize(self.column + 1, ' ');
                }
                self.line[self.column] = letter;
                self.column += 1;
                if self.column >= LIMIT {
                    self.finish();
                }
            }
        }
    }

    /// Moves the line to the finished text, and drops the start of a long text.
    fn finish(&mut self) {
        self.done.extend(self.line.drain(..));
        self.column = 0;
        if self.done.len() > 2 * LIMIT {
            let start = self.done.ceil_char_boundary(self.done.len() - LIMIT);
            let start = self.done[start..].find('\n').map_or(start, |end| start + end + 1);
            self.lost += self.done[..start].matches('\n').count();
            self.done.drain(..start);
        }
    }

    fn erase(&mut self, numbers: &str) {
        match numbers {
            "" | "0" => self.line.truncate(self.column),
            "2" => self.line.clear(),
            _ => {}
        }
    }
}

/// Returns the output of a program as in a terminal without colors. The start of a long output is
/// dropped.
pub fn printed(output: &str) -> String {
    let mut paper = Paper::default();
    paper.write(output);
    paper.text()
}

/// Removes the colors from a string. A string that is too long is cut off with `…`.
pub fn clean(text: &str) -> String {
    let mut paper = Paper::default();
    paper.write(&text[..text.floor_char_boundary(LIMIT)]);
    if text.len() > LIMIT {
        paper.write(" …");
    }
    paper.text()
}
