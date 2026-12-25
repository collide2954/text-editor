/// How many bytes of printed text are kept. Up to twice as many are there at a time.
const LIMIT: usize = 256 * 1024;

/// Printed text as a terminal shows it, but without colors.
#[derive(Clone, Debug, Default)]
pub struct Paper {
    /// The finished lines.
    done: String,
    line: Vec<char>,
    column: usize,
    control: Control,
    /// How many lines are gone from the start.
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
                    // A sequence without an end must not take all text that follows.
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

    /// Moves the line to the finished text, and lets go of the start of very long text.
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

/// Takes the colors out of a text. Very long text keeps its start, and `…` says so.
pub fn clean(text: &str) -> String {
    let mut paper = Paper::default();
    paper.write(&text[..text.floor_char_boundary(LIMIT)]);
    if text.len() > LIMIT {
        paper.write(" …");
    }
    paper.text()
}
