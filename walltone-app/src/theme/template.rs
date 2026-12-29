//! Fills in `${...}` in templates.
//!
//! The Electron app evaluated these as JavaScript. This understands the part of
//! it that is useful in a template: properties, methods of colours, strings and
//! numbers, arithmetic, and `$${` for a literal `${`.

use super::color::{round, Color};
use super::Theme;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Text(String),
    Number(f64),
    Color(Color),
    List(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl Value {
    fn text(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Number(number) => number.to_string(),
            Self::Color(color) => color.hex(),
            Self::List(items) => items.iter().map(Self::text).collect::<Vec<_>>().join(","),
            Self::Object(_) => "[object Object]".into(),
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Self::Text(_) => "text",
            Self::Number(_) => "a number",
            Self::Color(_) => "a colour",
            Self::List(_) => "a list",
            Self::Object(_) => "a group",
        }
    }
}

/// What templates can refer to: `wallpaper.*` and `theme.*`.
pub fn context(wallpaper: &[(&str, &str)], theme: Option<&Theme>) -> Value {
    let wallpaper = wallpaper
        .iter()
        .map(|(key, value)| ((*key).to_string(), Value::Text((*value).to_string())))
        .collect();
    let mut root = vec![("wallpaper".to_string(), Value::Object(wallpaper))];
    if let Some(theme) = theme {
        let scheme = |colors: &super::Scheme| {
            Value::Object(
                colors.iter().map(|(name, c)| ((*name).to_string(), Value::Color(*c))).collect(),
            )
        };
        let variants = |v: &super::Variants| {
            Value::Object(vec![
                ("dark".into(), scheme(&v.dark)),
                ("light".into(), scheme(&v.light)),
            ])
        };
        root.push((
            "theme".into(),
            Value::Object(vec![
                ("base16".into(), variants(&theme.base16)),
                ("material".into(), variants(&theme.material)),
            ]),
        ));
    }
    Value::Object(root)
}

/// Names reach shell commands and paths, so keep only harmless characters.
pub fn sanitize(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect::<String>()
        .to_lowercase()
}

pub fn render(template: &str, context: &Value) -> Result<String, String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find("${") {
        if at > 0 && rest.as_bytes()[at - 1] == b'$' {
            out.push_str(&rest[..at - 1]);
            out.push_str("${");
            rest = &rest[at + 2..];
            continue;
        }
        out.push_str(&rest[..at]);
        rest = &rest[at + 2..];
        // An empty `${}` was left alone, and so was one that never ends.
        let Some(end) = rest.find('}').filter(|end| *end > 0) else {
            out.push_str("${");
            continue;
        };
        let expression = &rest[..end];
        let value = evaluate(expression, context)
            .map_err(|error| format!("Failed to evaluate {}: {error}", expression.trim()))?;
        out.push_str(&value.text());
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn evaluate(expression: &str, context: &Value) -> Result<Value, String> {
    let tokens = tokenize(expression)?;
    let mut parser = Parser { tokens: &tokens, position: 0, context };
    let value = parser.sum()?;
    match parser.peek() {
        None => Ok(value),
        Some(token) => Err(format!("did not expect {token}")),
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Name(String),
    Number(f64),
    Text(String),
    Symbol(char),
}

impl std::fmt::Display for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Name(name) => write!(f, "`{name}`"),
            Self::Number(number) => write!(f, "`{number}`"),
            Self::Text(text) => write!(f, "\"{text}\""),
            Self::Symbol(symbol) => write!(f, "`{symbol}`"),
        }
    }
}

fn tokenize(source: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut chars = source.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c.is_ascii_digit() {
            let mut number = String::new();
            while let Some(&d) = chars.peek().filter(|d| d.is_ascii_digit() || **d == '.') {
                number.push(d);
                chars.next();
            }
            tokens.push(Token::Number(number.parse().map_err(|_| format!("bad number {number}"))?));
        } else if c.is_alphabetic() || c == '_' {
            let mut name = String::new();
            while let Some(&d) = chars.peek().filter(|d| d.is_alphanumeric() || **d == '_') {
                name.push(d);
                chars.next();
            }
            tokens.push(Token::Name(name));
        } else if c == '"' || c == '\'' {
            chars.next();
            let mut text = String::new();
            loop {
                match chars.next() {
                    Some(d) if d == c => break,
                    Some('\\') => match chars.next() {
                        Some('n') => text.push('\n'),
                        Some('t') => text.push('\t'),
                        Some(d) => text.push(d),
                        None => return Err("a quote is not closed".into()),
                    },
                    Some(d) => text.push(d),
                    None => return Err("a quote is not closed".into()),
                }
            }
            tokens.push(Token::Text(text));
        } else if ".,()[]+-*/%".contains(c) {
            chars.next();
            tokens.push(Token::Symbol(c));
        } else {
            return Err(format!("`{c}` is not supported in templates"));
        }
    }
    Ok(tokens)
}

struct Parser<'a> {
    tokens: &'a [Token],
    position: usize,
    context: &'a Value,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }

    fn accept(&mut self, symbol: char) -> bool {
        let found = self.peek() == Some(&Token::Symbol(symbol));
        self.position += usize::from(found);
        found
    }

    fn expect(&mut self, symbol: char) -> Result<(), String> {
        if self.accept(symbol) {
            return Ok(());
        }
        Err(self.peek().map_or_else(
            || format!("`{symbol}` is missing"),
            |token| format!("expected `{symbol}` instead of {token}"),
        ))
    }

    fn sum(&mut self) -> Result<Value, String> {
        let mut left = self.product()?;
        loop {
            if self.accept('+') {
                let right = self.product()?;
                left = match (&left, &right) {
                    (Value::Number(a), Value::Number(b)) => Value::Number(a + b),
                    _ => Value::Text(left.text() + &right.text()),
                };
            } else if self.accept('-') {
                left = Value::Number(number(&left)? - number(&self.product()?)?);
            } else {
                return Ok(left);
            }
        }
    }

    fn product(&mut self) -> Result<Value, String> {
        let mut left = self.sign()?;
        loop {
            if self.accept('*') {
                left = Value::Number(number(&left)? * number(&self.sign()?)?);
            } else if self.accept('/') {
                left = Value::Number(number(&left)? / number(&self.sign()?)?);
            } else if self.accept('%') {
                left = Value::Number(number(&left)? % number(&self.sign()?)?);
            } else {
                return Ok(left);
            }
        }
    }

    fn sign(&mut self) -> Result<Value, String> {
        if self.accept('-') {
            return Ok(Value::Number(-number(&self.sign()?)?));
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Value, String> {
        let mut value = match self.tokens.get(self.position).cloned() {
            Some(Token::Number(number)) => {
                self.position += 1;
                Value::Number(number)
            }
            Some(Token::Text(text)) => {
                self.position += 1;
                Value::Text(text)
            }
            Some(Token::Name(name)) => {
                self.position += 1;
                match name.as_str() {
                    "Math" => self.math()?,
                    "chroma" => self.chroma()?,
                    _ => property(self.context, &name)?,
                }
            }
            Some(Token::Symbol('(')) => {
                self.position += 1;
                let value = self.sum()?;
                self.expect(')')?;
                value
            }
            Some(token) => return Err(format!("did not expect {token}")),
            None => return Err("something is missing at the end".into()),
        };
        loop {
            if self.accept('.') {
                let name = self.name()?;
                value = if self.accept('(') {
                    let arguments = self.arguments()?;
                    call(&value, &name, &arguments)?
                } else {
                    property(&value, &name)?
                };
            } else if self.accept('[') {
                let key = self.sum()?;
                self.expect(']')?;
                value = property(&value, &key.text())?;
            } else {
                return Ok(value);
            }
        }
    }

    fn name(&mut self) -> Result<String, String> {
        match self.tokens.get(self.position) {
            Some(Token::Name(name)) => {
                self.position += 1;
                Ok(name.clone())
            }
            Some(token) => Err(format!("expected a name instead of {token}")),
            None => Err("a name is missing after the dot".into()),
        }
    }

    fn arguments(&mut self) -> Result<Vec<Value>, String> {
        let mut arguments = Vec::new();
        if self.accept(')') {
            return Ok(arguments);
        }
        loop {
            arguments.push(self.sum()?);
            if !self.accept(',') {
                self.expect(')')?;
                return Ok(arguments);
            }
        }
    }

    /// `chroma.color(...)`, to use a colour that is not part of the theme.
    fn chroma(&mut self) -> Result<Value, String> {
        self.expect('.')?;
        let name = self.name()?;
        self.expect('(')?;
        match (name.as_str(), self.arguments()?.as_slice()) {
            ("color", [color @ Value::Color(_)]) => Ok(color.clone()),
            ("color", [Value::Text(text)]) => Color::parse(text)
                .map(Value::Color)
                .ok_or_else(|| format!("\"{text}\" is not a colour like #1a2b3c")),
            _ => Err(format!("chroma.{name} is not supported in templates")),
        }
    }

    fn math(&mut self) -> Result<Value, String> {
        self.expect('.')?;
        let name = self.name()?;
        self.expect('(')?;
        let arguments = self.arguments()?;
        let numbers = arguments.iter().map(number).collect::<Result<Vec<_>, _>>()?;
        let result = match (name.as_str(), numbers.as_slice()) {
            ("round", [n]) => round(*n),
            ("floor", [n]) => n.floor(),
            ("ceil", [n]) => n.ceil(),
            ("abs", [n]) => n.abs(),
            ("min", [first, rest @ ..]) => rest.iter().fold(*first, |a, b| a.min(*b)),
            ("max", [first, rest @ ..]) => rest.iter().fold(*first, |a, b| a.max(*b)),
            _ => return Err(format!("Math.{name} is not supported in templates")),
        };
        Ok(Value::Number(result))
    }
}

fn number(value: &Value) -> Result<f64, String> {
    match value {
        Value::Number(number) => Ok(*number),
        Value::Text(text) => text.trim().parse().map_err(|_| format!("\"{text}\" is not a number")),
        other => Err(format!("expected a number, not {}", other.kind())),
    }
}

fn property(value: &Value, name: &str) -> Result<Value, String> {
    let found = match value {
        Value::Object(entries) => {
            entries.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone())
        }
        Value::Color(color) => match name {
            "r" => Some(Value::Number(color.r)),
            "g" => Some(Value::Number(color.g)),
            "b" => Some(Value::Number(color.b)),
            "a" => Some(Value::Number(color.a)),
            _ => None,
        },
        Value::List(items) if name == "length" => Some(Value::Number(items.len() as f64)),
        Value::List(items) => name.parse::<usize>().ok().and_then(|i| items.get(i).cloned()),
        Value::Text(text) if name == "length" => Some(Value::Number(text.chars().count() as f64)),
        _ => None,
    };
    found.ok_or_else(|| match value {
        Value::Object(entries) => {
            let names: Vec<_> = entries.iter().map(|(key, _)| key.as_str()).collect();
            format!("there is no `{name}`, only {}", names.join(", "))
        }
        other => format!("{} has no `{name}`", other.kind()),
    })
}

fn call(value: &Value, name: &str, arguments: &[Value]) -> Result<Value, String> {
    let amount = || arguments.first().map_or(Ok(1.0), number);
    let mode = || arguments.first().map_or_else(|| "rgb".to_string(), Value::text);
    let list = |numbers: &[f64]| Value::List(numbers.iter().copied().map(Value::Number).collect());
    let result = match (value, name) {
        (value, "toString") if arguments.is_empty() => Value::Text(value.text()),

        (Value::Color(c), "hex") => {
            let alpha = format!("{:02x}", round(c.a.clamp(0.0, 1.0) * 255.0) as u8);
            Value::Text(match mode().as_str() {
                "argb" => format!("#{alpha}{}", &c.hex()[1..]),
                "rgba" => c.hex() + &alpha,
                _ => c.hex(),
            })
        }
        (Value::Color(c), "css") => Value::Text(css(*c, &mode())),
        (Value::Color(c), "rgb") => list(&c.to_bytes().map(f64::from)),
        (Value::Color(c), "rgba") => {
            let [r, g, b] = c.to_bytes().map(f64::from);
            list(&[r, g, b, c.a])
        }
        (Value::Color(c), "hsl") => list(&c.hsl()),
        (Value::Color(c), "luminance") if arguments.is_empty() => Value::Number(c.luminance()),
        (Value::Color(c), "alpha") => match arguments {
            [] => Value::Number(c.a),
            _ => Value::Color(Color { a: amount()?, ..*c }),
        },
        (Value::Color(c), "darker" | "darken") => Value::Color(c.darker(amount()?)),
        (Value::Color(c), "brighter" | "brighten") => Value::Color(c.brighter(amount()?)),
        (Value::Color(c), "saturate") => Value::Color(c.saturate(amount()?)),
        (Value::Color(c), "desaturate") => Value::Color(c.saturate(-amount()?)),

        (Value::Text(text), "toUpperCase") => Value::Text(text.to_uppercase()),
        (Value::Text(text), "toLowerCase") => Value::Text(text.to_lowercase()),
        (Value::Text(text), "trim") => Value::Text(text.trim().into()),
        (Value::Text(text), "slice" | "substring") => {
            let length = text.chars().count() as f64;
            let at = |i: usize, default: f64| -> Result<usize, String> {
                let index = arguments.get(i).map_or(Ok(default), number)?;
                Ok(if index < 0.0 { length + index } else { index }.clamp(0.0, length) as usize)
            };
            let (start, end) = (at(0, 0.0)?, at(1, length)?);
            Value::Text(text.chars().take(end).skip(start).collect())
        }
        (Value::Text(text), "replace" | "replaceAll") => {
            let [from, to] = arguments else { return Err(format!("{name} needs two values")) };
            let limit = if name == "replace" { 1 } else { usize::MAX };
            Value::Text(text.replacen(&from.text(), &to.text(), limit))
        }

        (Value::Number(n), "toFixed") => {
            let digits = arguments.first().map_or(Ok(0.0), number)?.clamp(0.0, 20.0) as usize;
            Value::Text(format!("{n:.digits$}"))
        }
        (Value::List(items), "join") => {
            let separator = arguments.first().map_or_else(|| ",".into(), Value::text);
            Value::Text(items.iter().map(Value::text).collect::<Vec<_>>().join(&separator))
        }
        _ => return Err(format!("{} has no `{name}()`", value.kind())),
    };
    Ok(result)
}

fn css(color: Color, mode: &str) -> String {
    let hundredths = |v: f64| round(v * 100.0) / 100.0;
    if mode == "hsl" {
        let [h, s, l] = color.hsl();
        let (h, s, l) = (hundredths(h), hundredths(s * 100.0), hundredths(l * 100.0));
        return if color.a < 1.0 {
            format!("hsla({h},{s}%,{l}%,{})", hundredths(color.a))
        } else {
            format!("hsl({h},{s}%,{l}%)")
        };
    }
    let [r, g, b] = color.to_bytes();
    if color.a < 1.0 {
        format!("rgba({r},{g},{b},{})", color.a)
    } else {
        format!("rgb({r},{g},{b})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Variants;

    fn sample() -> Value {
        let scheme = vec![("base00", Color::new(58, 123, 213)), ("base0A", Color::new(1, 2, 3))];
        let variants = Variants { dark: scheme.clone(), light: scheme };
        let theme = Theme { base16: variants.clone(), material: variants };
        context(&[("id", "42"), ("name", "forest")], Some(&theme))
    }

    fn check(template: &str, expected: &str) {
        assert_eq!(render(template, &sample()).as_deref(), Ok(expected), "{template}");
    }

    #[test]
    fn plain_paths() {
        check("bg=${theme.base16.dark.base00};", "bg=#3a7bd5;");
        check("${ theme.base16.light.base0A } ${wallpaper.name}", "#010203 forest");
        check("~/.cache/${wallpaper.id}.png", "~/.cache/42.png");
        check("${theme['base16'][\"dark\"].base00}", "#3a7bd5");
    }

    #[test]
    fn other_dollars_are_left_alone() {
        check("$HOME costs $5 $${literal} ${}", "$HOME costs $5 ${literal} ${}");
        check("héllo ${wallpaper.name} ✓", "héllo forest ✓");
        check("${wallpaper.name", "${wallpaper.name");
    }

    /// Checked against the output of chroma.ts.
    #[test]
    fn color_methods() {
        check("${theme.base16.dark.base00.darker().hex()}", "#0050a3");
        check("${theme.base16.dark.base00.brighter(1)}", "#75aaff");
        check("${theme.base16.dark.base00.css()}", "rgb(58,123,213)");
        check("${theme.base16.dark.base00.alpha(0.5).css()}", "rgba(58,123,213,0.5)");
        check("${theme.base16.dark.base00.alpha(0.5).hex('rgba')}", "#3a7bd580");
        check("${theme.base16.dark.base00.css('hsl')}", "hsl(214.84,64.85%,53.14%)");
        check("${theme.base16.dark.base00.rgb().join(', ')}", "58, 123, 213");
        check("${theme.base16.dark.base00.rgb()[1]}", "123");
        check("${chroma.color('#3a7bd5').darken(1)}", "#0050a3");
        check("${chroma.color(theme.base16.dark.base0A)}", "#010203");
    }

    #[test]
    fn text_and_numbers() {
        check("${theme.base16.dark.base00.hex().slice(1)}", "3a7bd5");
        check("${theme.base16.dark.base00.hex().replace('#', '0x').toUpperCase()}", "0X3A7BD5");
        check("${(theme.base16.dark.base00.r / 255).toFixed(3)}", "0.227");
        check("${Math.round(7 / 2) + 1}", "5");
        check("${'a' + 1 + 2}", "a12");
        check("${2 + 3 * -4}", "-10");
    }

    #[test]
    fn mistakes_are_explained() {
        let error = |template: &str| render(template, &sample()).unwrap_err();
        assert!(error("${theme.base17}").contains("only base16, material"));
        assert!(error("${theme.base16.dark.base00.nope()}").contains("no `nope()`"));
        assert!(error("${a ? b : c}").contains("not supported"));
        assert!(error("${wallpaper.}").contains("missing"));
        for nonsense in ["${(}", "${)}", "${1 +}", "${'open}", "${[}", "${.}", "${1.2.3}"] {
            error(nonsense);
        }
    }

    #[test]
    fn names_are_made_harmless() {
        assert_eq!(sanitize("My Wall; rm -rf /"), "mywallrm-rf");
    }
}
