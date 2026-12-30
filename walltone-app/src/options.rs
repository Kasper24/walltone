//! What the creator of a scene lets people change about it.

use crate::theme::color::Color;
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// What was changed, by the key of the option. The text is what
/// `linux-wallpaperengine` understands.
pub type Changes = BTreeMap<String, String>;

#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub key: String,
    pub label: String,
    pub control: Control,
    condition: Option<Condition>,
    /// The engine would show another colour than the one it was made with.
    misread: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Control {
    /// Begins a group.
    Heading,
    /// Something to read.
    Note,
    Switch(bool),
    Slider {
        value: f64,
        min: f64,
        max: f64,
        step: f64,
        decimals: usize,
    },
    Color(Color),
    /// Values and what they are called.
    List {
        value: String,
        options: Vec<(String, String)>,
    },
    Text(String),
}

impl Choice {
    fn parse(key: &str, raw: &Value) -> Option<Self> {
        let number = |name: &str| match &raw[name] {
            Value::Number(number) => number.as_f64(),
            Value::String(text) => {
                text.trim().parse().ok().filter(|number: &f64| number.is_finite())
            }
            _ => None,
        };
        let value = &raw["value"];
        let control = match raw["type"].as_str().unwrap_or("group") {
            "group" => Control::Heading,
            "text" => Control::Note,
            "bool" => Control::Switch(value.as_bool().unwrap_or_default()),
            "slider" => {
                let (min, max) = (number("min")?, number("max")?);
                if min >= max {
                    return None;
                }
                let whole = raw["fraction"] == false;
                let precision =
                    number("precision").map_or(2, |digits| digits.clamp(0.0, 4.0) as usize);
                let step = number("step").filter(|step| *step > 0.0 && *step < max - min);
                Control::Slider {
                    value: number("value")?,
                    min,
                    max,
                    step: step.unwrap_or(if whole { 1.0 } else { 0.01 }),
                    decimals: if whole { 0 } else { precision },
                }
            }
            "color" => Control::Color(color(value.as_str()?)?),
            "combo" => {
                let options = raw["options"].as_array()?.iter();
                let options = options.filter_map(|option| {
                    let value = plain(&option["value"])?;
                    let label = readable(option["label"].as_str().unwrap_or(&value));
                    Some((value, label))
                });
                Control::List { value: plain(value)?, options: options.collect() }
            }
            "textinput" => Control::Text(value.as_str().unwrap_or_default().into()),
            // Files, which the engine would not load, and shortcuts.
            _ => return None,
        };
        let condition = raw["condition"].as_str().and_then(Condition::parse);
        let label = readable(raw["text"].as_str().unwrap_or(key));
        if label.is_empty() && matches!(control, Control::Heading | Control::Note) {
            return None;
        }
        let label = if label.is_empty() { readable(key) } else { label };
        // White is written as `1 1 1`, which the engine takes for nearly black:
        // without a point it expects numbers up to 255.
        let misread = matches!(&control, Control::Color(color) if color.to_bytes() != [0; 3])
            && !value.as_str().unwrap_or_default().contains('.');
        Some(Self { key: key.into(), label, control, condition, misread })
    }

    /// With what was changed about it.
    pub fn current(&self, changes: &Changes) -> Control {
        let mut control = self.control.clone();
        let Some(text) = changes.get(&self.key) else { return control };
        match &mut control {
            Control::Heading | Control::Note => {}
            Control::Switch(on) => *on = text == "true",
            Control::Slider { value, .. } => *value = text.parse().unwrap_or(*value),
            Control::Color(value) => *value = color(text).unwrap_or(*value),
            Control::List { value, .. } | Control::Text(value) => value.clone_from(text),
        }
        control
    }

    /// Remembers it, unless that is how it was made.
    pub fn change(&self, to: &Control, changes: &mut Changes) {
        let as_made = match (to, &self.control) {
            // Pickers know fewer colours than there are.
            (Control::Color(to), Control::Color(from)) => to.to_bytes() == from.to_bytes(),
            (to, from) => to == from,
        };
        if as_made {
            changes.remove(&self.key);
        } else if let Some(text) = to.text() {
            changes.insert(self.key.clone(), text);
        }
    }
}

impl Control {
    fn text(&self) -> Option<String> {
        Some(match self {
            Self::Heading | Self::Note => return None,
            Self::Switch(on) => on.to_string(),
            Self::Slider { value, decimals, .. } => format!("{value:.decimals$}"),
            Self::Color(color) => {
                // Without a point it would be a number up to 255, and with a # the
                // engine mixes up the channels.
                let [r, g, b] = color.to_bytes().map(|byte| f64::from(byte) / 255.0);
                format!("{r:.5} {g:.5} {b:.5}")
            }
            Self::List { value, .. } => value.clone(),
            Self::Text(text) => text.replace(char::is_control, " "),
        })
    }

    fn operand(&self) -> Operand {
        match self {
            Self::Switch(on) => Operand::Bool(*on),
            Self::Slider { value, .. } => Operand::Number(*value),
            Self::List { value, .. } | Self::Text(value) => Operand::Text(value.clone()),
            Self::Heading | Self::Note | Self::Color(_) => Operand::Text(String::new()),
        }
    }
}

/// What the engine has to be told about the scene in a folder, so that it looks
/// like it was made and with these changes.
pub fn for_engine(folder: &Path, changes: &Changes) -> Changes {
    let misread = read(folder).into_iter().filter(|choice| choice.misread);
    let mut all: Changes =
        misread.filter_map(|choice| Some((choice.key, choice.control.text()?))).collect();
    all.extend(changes.clone());
    all
}

/// Everything that can be changed about the scene in a folder.
pub fn read(folder: &Path) -> Vec<Choice> {
    let Ok(text) = std::fs::read(folder.join("project.json")) else { return Vec::new() };
    let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&text);
    let Ok(project) = serde_json::from_slice::<Value>(text) else { return Vec::new() };
    let mut choices = parse(&project);
    // Nearly all of them have it, for the windows of Wallpaper Engine. Hardly
    // any scene does something with it.
    if choices.iter().any(|choice| choice.key == SCHEME) && !uses(folder, SCHEME) {
        choices.retain(|choice| choice.key != SCHEME);
    }
    // Nothing to change, only things to read.
    if choices.iter().all(|choice| matches!(choice.control, Control::Heading | Control::Note)) {
        choices.clear();
    }
    choices
}

const SCHEME: &str = "schemecolor";

fn parse(project: &Value) -> Vec<Choice> {
    let Some(properties) = project["general"]["properties"].as_object() else { return Vec::new() };
    let place = |raw: &Value, name: &str| raw[name].as_f64().unwrap_or_default();
    let mut properties: Vec<_> = properties.iter().collect();
    properties.sort_by(|(_, a), (_, b)| {
        let order = |name| place(a, name).total_cmp(&place(b, name));
        order("order").then_with(|| order("index"))
    });
    properties.into_iter().filter_map(|(key, raw)| Choice::parse(key, raw)).collect()
}

/// Those that matter with what is chosen in the others.
pub fn visible<'a>(choices: &'a [Choice], changes: &Changes) -> Vec<&'a Choice> {
    let value = |name: &str| {
        let choice = choices.iter().find(|choice| choice.key.eq_ignore_ascii_case(name))?;
        Some(choice.current(changes).operand())
    };
    let shown = |choice: &&Choice| {
        // What nobody understands is better shown than missing.
        let result = choice.condition.as_ref().and_then(|condition| condition.evaluate(&value));
        result.is_none_or(|result| result.is_true())
    };
    choices.iter().filter(shown).collect()
}

/// Whether the main file of a scene mentions something.
fn uses(folder: &Path, word: &str) -> bool {
    let scene = std::fs::read(folder.join("scene.json"));
    let scene = scene.or_else(|_| packed_scene(&folder.join("scene.pkg"))).unwrap_or_default();
    scene.windows(word.len()).any(|part| part == word.as_bytes())
}

/// Finds `scene.json` in a package: a list of names with places and sizes, and
/// then all the files after each other.
fn packed_scene(package: &Path) -> std::io::Result<Vec<u8>> {
    const LARGEST: u32 = 64 << 20;
    let bad = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let mut file = std::io::BufReader::new(File::open(package)?);
    let number = |file: &mut dyn Read| {
        let mut bytes = [0; 4];
        file.read_exact(&mut bytes).map(|()| u32::from_le_bytes(bytes))
    };
    let text = |file: &mut dyn Read| {
        let length = number(file)?;
        let mut bytes = vec![0; if length > 4096 { return Err(bad()) } else { length as usize }];
        file.read_exact(&mut bytes).map(|()| bytes)
    };
    text(&mut file)?;
    let mut found = None;
    for _ in 0..number(&mut file)? {
        let name = text(&mut file)?;
        let (place, size) = (number(&mut file)?, number(&mut file)?);
        if name == b"scene.json" {
            found = Some((place, size));
        }
    }
    let (place, size) = found.filter(|(_, size)| *size <= LARGEST).ok_or_else(bad)?;
    file.seek(SeekFrom::Current(place.into()))?;
    let mut scene = Vec::new();
    file.take(size.into()).read_to_end(&mut scene)?;
    Ok(scene)
}

fn plain(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(on) => Some(on.to_string()),
        _ => None,
    }
}

/// Three shares of red, green and blue.
fn color(text: &str) -> Option<Color> {
    let mut channels = [0; 3];
    let mut parts = text.split([' ', ',']).filter(|part| !part.is_empty());
    for channel in &mut channels {
        let share: f64 = parts.next()?.parse().ok()?;
        *channel = (share.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    Some(Color::new(channels[0], channels[1], channels[2]))
}

/// Creators may use HTML, for pictures and links too.
fn readable(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        let tag = &rest[start + 1..];
        // Also a sign, as in "speed < 1".
        let is_tag = tag.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!'));
        let end = tag.find('>').filter(|_| is_tag);
        text.push_str(&rest[..start]);
        match end {
            Some(end) => {
                text.push(' ');
                rest = &tag[end + 1..];
            }
            None => {
                text.push('<');
                rest = tag;
            }
        }
    }
    text.push_str(rest);
    for (code, sign) in [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ] {
        text = text.replace(code, sign);
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    // Wallpaper Engine has its own words for these.
    let known = text.strip_prefix("ui_browse_properties_").or_else(|| text.strip_prefix("ui_"));
    known.map_or(text.clone(), |name| crate::ui::style::title(&name.replace('_', " ")))
}

// ---- conditions -------------------------------------------------------------

/// When an option is of use, such as `clock.value == true && size.value > 1`.
#[derive(Debug, Clone, PartialEq)]
enum Condition {
    Is(Operand),
    /// What is chosen in another option.
    Of(String),
    Not(Box<Condition>),
    Both(Box<Condition>, Box<Condition>),
    Either(Box<Condition>, Box<Condition>),
    Compare(Box<Condition>, Sign, Box<Condition>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sign {
    Equal,
    Different,
    Less,
    AtMost,
    More,
    AtLeast,
}

/// They are JavaScript, so everything can be compared with everything.
#[derive(Debug, Clone, PartialEq)]
enum Operand {
    Bool(bool),
    Number(f64),
    Text(String),
}

impl Operand {
    fn is_true(&self) -> bool {
        match self {
            Self::Bool(on) => *on,
            Self::Number(number) => *number != 0.0 && !number.is_nan(),
            Self::Text(text) => !text.is_empty(),
        }
    }

    fn number(&self) -> f64 {
        match self {
            Self::Bool(on) => f64::from(u8::from(*on)),
            Self::Number(number) => *number,
            Self::Text(text) if text.trim().is_empty() => 0.0,
            Self::Text(text) => text.trim().parse().unwrap_or(f64::NAN),
        }
    }

    fn compare(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => Some(a.cmp(b)),
            _ => self.number().partial_cmp(&other.number()),
        }
    }
}

impl Condition {
    /// Nothing for what is empty or something else.
    fn parse(text: &str) -> Option<Self> {
        // Enough for all there are, and not for those that would take forever.
        let text = text.trim().trim_end_matches(';');
        let mut parser = Parser { rest: Some(text).filter(|text| text.len() < 2000)? };
        let condition = parser.either()?;
        parser.rest.trim().is_empty().then_some(condition)
    }

    /// Nothing if it is about an option that does not exist.
    fn evaluate(&self, value: &impl Fn(&str) -> Option<Operand>) -> Option<Operand> {
        Some(match self {
            Self::Is(operand) => operand.clone(),
            Self::Of(name) => value(name)?,
            Self::Not(inner) => Operand::Bool(!inner.evaluate(value)?.is_true()),
            Self::Both(a, b) => {
                let a = a.evaluate(value)?;
                if a.is_true() {
                    b.evaluate(value)?
                } else {
                    a
                }
            }
            Self::Either(a, b) => {
                let a = a.evaluate(value)?;
                if a.is_true() {
                    a
                } else {
                    b.evaluate(value)?
                }
            }
            Self::Compare(a, sign, b) => {
                let order = a.evaluate(value)?.compare(&b.evaluate(value)?);
                Operand::Bool(match sign {
                    Sign::Equal => order == Some(Ordering::Equal),
                    Sign::Different => order != Some(Ordering::Equal),
                    Sign::Less => order == Some(Ordering::Less),
                    Sign::AtMost => order.is_some_and(Ordering::is_le),
                    Sign::More => order == Some(Ordering::Greater),
                    Sign::AtLeast => order.is_some_and(Ordering::is_ge),
                })
            }
        })
    }
}

struct Parser<'a> {
    rest: &'a str,
}

impl Parser<'_> {
    fn skip(&mut self, sign: &str) -> bool {
        self.rest = self.rest.trim_start();
        let rest = self.rest.strip_prefix(sign);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    fn either(&mut self) -> Option<Condition> {
        let mut left = self.both()?;
        while self.skip("||") {
            left = Condition::Either(left.into(), self.both()?.into());
        }
        Some(left)
    }

    fn both(&mut self) -> Option<Condition> {
        let mut left = self.comparison()?;
        while self.skip("&&") {
            left = Condition::Both(left.into(), self.comparison()?.into());
        }
        Some(left)
    }

    fn comparison(&mut self) -> Option<Condition> {
        let left = self.single()?;
        // The long ones first, as they begin with the short ones.
        let signs = [
            ("===", Sign::Equal),
            ("!==", Sign::Different),
            ("==", Sign::Equal),
            ("!=", Sign::Different),
            ("<=", Sign::AtMost),
            (">=", Sign::AtLeast),
            ("<", Sign::Less),
            (">", Sign::More),
        ];
        let Some((_, sign)) = signs.into_iter().find(|(text, _)| self.skip(text)) else {
            return Some(left);
        };
        Some(Condition::Compare(left.into(), sign, self.single()?.into()))
    }

    fn single(&mut self) -> Option<Condition> {
        if self.skip("!") {
            return Some(Condition::Not(self.single()?.into()));
        }
        if self.skip("(") {
            let inner = self.either()?;
            return self.skip(")").then_some(inner);
        }
        for quote in ['"', '\''] {
            if let Some(rest) = self.rest.strip_prefix(quote) {
                let (text, rest) = rest.split_once(quote)?;
                self.rest = rest;
                return Some(Condition::Is(Operand::Text(text.into())));
            }
        }
        let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '-' | '$');
        let end = self.rest.find(|c| !is_part(c)).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        Some(match word {
            "" => return None,
            "true" => Condition::Is(Operand::Bool(true)),
            "false" => Condition::Is(Operand::Bool(false)),
            _ => match word.parse() {
                Ok(number) => Condition::Is(Operand::Number(number)),
                Err(_) => Condition::Of(word.strip_suffix(".value").unwrap_or(word).into()),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn project() -> Value {
        json!({ "general": { "properties": {
            "size": { "type": "slider", "text": "Size", "order": 3, "value": 1, "min": 0, "max": 2,
                      "step": 0.1, "fraction": true, "precision": 1, "condition": "clock.value" },
            "clock": { "type": "bool", "text": "<b>Show</b> the&nbsp;clock", "order": 2, "value": false },
            "about": { "type": "group", "text": "Clock", "order": 1 },
            "link": { "type": "text", "text": "<hr><a href='https://a.b'><img src='c'></a>", "order": 0 },
            "mode": { "type": "combo", "text": "Mode", "order": 4, "value": 1,
                      "options": [{ "label": "Day", "value": 1 }, { "label": "Night", "value": "2" }] },
            "moon": { "type": "color", "text": "Moon", "order": 5, "value": "1 0.5 0",
                      "condition": "mode.value == 2 && !(clock.value == true)" },
            "picture": { "type": "scenetexture", "text": "Picture", "order": 6, "value": "" },
        } } })
    }

    #[test]
    fn choices_are_in_order_and_depend_on_each_other() {
        let choices = parse(&project());
        let labels: Vec<_> = choices.iter().map(|choice| choice.label.as_str()).collect();
        assert_eq!(labels, ["Clock", "Show the clock", "Size", "Mode", "Moon"]);

        let mut changes = Changes::new();
        let names = |changes: &Changes| {
            visible(&choices, changes).iter().map(|c| c.key.clone()).collect::<Vec<_>>()
        };
        assert_eq!(names(&changes), ["about", "clock", "mode"]);
        choices[1].change(&Control::Switch(true), &mut changes);
        assert_eq!(names(&changes), ["about", "clock", "size", "mode"]);
        changes = [("mode".into(), "2".into())].into();
        assert_eq!(names(&changes), ["about", "clock", "mode", "moon"]);
    }

    #[test]
    fn colors_the_engine_would_misread() {
        let folder = std::env::temp_dir().join(format!("walltone-colors-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let color = |value: &str| json!({ "type": "color", "text": "A", "value": value });
        let project = json!({ "general": { "properties": {
            "white": color("1 1 1"), "black": color("0 0 0"), "red": color("1 0.0 0"),
            "blue": color("0 0 1"), "schemecolor": color("1 1 1"),
        } } });
        std::fs::write(folder.join("project.json"), project.to_string()).unwrap();
        let changes = Changes::from([("blue".into(), "changed".into())]);
        let all = for_engine(&folder, &changes);
        let expected = [("blue", "changed"), ("white", "1.00000 1.00000 1.00000")];
        assert_eq!(all, expected.map(|(key, text)| (key.into(), text.into())).into());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn only_changes_are_kept() {
        let choices = parse(&project());
        let mut changes = Changes::new();
        for choice in &choices {
            choice.change(&choice.current(&Changes::new()), &mut changes);
        }
        assert!(changes.is_empty());

        let Control::Slider { min, max, step, decimals, .. } = choices[2].control else { panic!() };
        let half = Control::Slider { value: 0.500_000_01, min, max, step, decimals };
        choices[2].change(&half, &mut changes);
        choices[4].change(&Control::Color(Color::new(255, 0, 51)), &mut changes);
        assert_eq!(changes["size"], "0.5");
        assert_eq!(changes["moon"], "1.00000 0.00000 0.20000");
        assert_eq!(choices[4].current(&changes), Control::Color(Color::new(255, 0, 51)));
        choices[4].change(&choices[4].control, &mut changes);
        assert_eq!(changes.len(), 1);
    }

    #[test]
    fn conditions() {
        let value = |name: &str| match name {
            "on" => Some(Operand::Bool(true)),
            "size" => Some(Operand::Number(3.0)),
            "mode" => Some(Operand::Text("2".into())),
            "word" => Some(Operand::Text("always".into())),
            _ => None,
        };
        let is = |text: &str| {
            Condition::parse(text).and_then(|c| c.evaluate(&value)).map(|result| result.is_true())
        };
        for text in [
            "on.value",
            "on.value == true && size.value == 3;",
            "on.value==1",
            "mode.value > 1 && mode.value<=2",
            "mode.value === '2'",
            "word.value==\"nomusic\"||word.value==\"always\"",
            "!(size.value != 3)",
            "off.value || on.value == false || on.value",
        ] {
            let expected = if text.starts_with("off") { None } else { Some(true) };
            assert_eq!(is(text), expected, "{text}");
        }
        for text in ["!on.value", "size.value < 3", "word.value > 1", "mode.value==1 || false"] {
            assert_eq!(is(text), Some(false), "{text}");
        }
        for text in ["", "on.value =", "on.value = true", "(on.value", "on.value on.value", "a(1)"]
        {
            assert_eq!(is(text), None, "{text}");
        }
        assert_eq!(Condition::parse(&"(".repeat(100_000)), None);
        assert_eq!(Condition::parse(&"!".repeat(1_999)), None);
    }

    #[test]
    fn labels_are_plain() {
        assert_eq!(readable("ui_browse_properties_scheme_color"), "Scheme color");
        assert_eq!(readable("a < b &amp;&lt; <br/>c<"), "a < b &< c<");
        assert_eq!(readable("<center><img src='x'></center>"), "");
    }

    #[test]
    fn looks_into_packages() {
        let folder = std::env::temp_dir().join(format!("walltone-options-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let text = |text: &str| [&(text.len() as u32).to_le_bytes()[..], text.as_bytes()].concat();
        let files = [("a.tex", "schemecolor"), ("scene.json", r#"{"user":"glow"}"#)];
        let mut package = [text("PKGV0001"), 2_u32.to_le_bytes().to_vec()].concat();
        let mut place = 0_u32;
        for (name, contents) in files {
            package.extend(text(name));
            package.extend(place.to_le_bytes());
            package.extend((contents.len() as u32).to_le_bytes());
            place += contents.len() as u32;
        }
        files.iter().for_each(|(_, contents)| package.extend(contents.as_bytes()));
        std::fs::write(folder.join("scene.pkg"), &package).unwrap();
        assert!(uses(&folder, "glow") && !uses(&folder, SCHEME));
        std::fs::write(folder.join("scene.pkg"), &package[..20]).unwrap();
        assert!(!uses(&folder, "glow"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// `WALLTONE_TEST_PROJECTS` is a folder full of them.
    #[test]
    #[ignore = "needs wallpapers from the workshop"]
    fn reads_real_projects() {
        let folder = std::env::var("WALLTONE_TEST_PROJECTS").unwrap();
        let (mut with, mut all, mut ignored) = (0, 0, Vec::new());
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let choices = read(&entry.path());
            with += usize::from(!choices.is_empty());
            all += choices.len();
            let text = std::fs::read(entry.path().join("project.json")).unwrap_or_default();
            let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&text);
            let project: Value = serde_json::from_slice(text).unwrap_or_default();
            for (key, raw) in project["general"]["properties"].as_object().into_iter().flatten() {
                let condition = raw["condition"].as_str().unwrap_or_default();
                if !condition.trim().is_empty() && Condition::parse(condition).is_none() {
                    ignored.push(format!("condition {condition}"));
                }
                if Choice::parse(key, raw).is_none() {
                    ignored.push(format!("{} {key}", raw["type"]));
                }
            }
        }
        println!("{with} projects with {all} options, not understood: {ignored:#?}");
    }
}
