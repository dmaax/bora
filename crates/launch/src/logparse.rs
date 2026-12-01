//! Port of Prism's game-log parsing: `MessageLevel` (launcher/MessageLevel.h),
//! `MessageLevel::takeFromLine`/`takeFromLauncherLine` and the stateful
//! `LogParser` (launcher/logs/LogParser.cpp) that turns the raw stdout/stderr
//! byte stream into levelled console lines.
//!
//! Game output arrives line-by-line on two channels (stdout, stderr), each with
//! its own parser instance (`LaunchTask::parseXmlLogs`). A line may be:
//! * plain text — passed through with a level from `guess_level` (or the
//!   `!![LEVEL]!` prefix from our in-JVM helper, `take_from_line`);
//! * a complete log4j `Event` (log4j's XMLLayout, what Minecraft emits with the
//!   XML logger config) — becomes a `LogEntry` with the event's own level;
//! * an incomplete `Event` start — buffered until the remaining lines arrive
//!   (joined back with the `\n` they were split on).
//!
//! Text that merely looks like the start of an event (`<`, `<log`,
//! `<log4j:eventually`, an `<html>` tag) must not be held back: lines reach the
//! parser whole, so a partial `<log4j:event` can never be completed by later
//! input unless the buffer already looks exactly like one (Prism #5825).

use chrono::{Local, TimeZone};

/// `MessageLevelValue` + the name mapping from `MessageLevel::mapping()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageLevel {
    Unknown,
    StdOut,
    StdErr,
    Launcher,
    Trace,
    Debug,
    Info,
    Message,
    Warning,
    Error,
    Fatal,
}

impl MessageLevel {
    /// `MessageLevel::fromName` — uppercase, then the mapping; anything else
    /// (including `StdOut`/`StdErr`, which have no names) is `Unknown`.
    pub fn from_name(name: &str) -> MessageLevel {
        match name.trim().to_ascii_uppercase().as_str() {
            "UNKNOWN" => MessageLevel::Unknown,
            "LAUNCHER" => MessageLevel::Launcher,
            "TRACE" => MessageLevel::Trace,
            "DEBUG" => MessageLevel::Debug,
            "INFO" => MessageLevel::Info,
            "MESSAGE" => MessageLevel::Message,
            "WARNING" | "WARN" => MessageLevel::Warning,
            "ERROR" | "CRITICAL" => MessageLevel::Error,
            "FATAL" => MessageLevel::Fatal,
            _ => MessageLevel::Unknown,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            MessageLevel::Unknown => "UNKNOWN",
            MessageLevel::StdOut => "STDOUT",
            MessageLevel::StdErr => "STDERR",
            MessageLevel::Launcher => "LAUNCHER",
            MessageLevel::Trace => "TRACE",
            MessageLevel::Debug => "DEBUG",
            MessageLevel::Info => "INFO",
            MessageLevel::Message => "MESSAGE",
            MessageLevel::Warning => "WARNING",
            MessageLevel::Error => "ERROR",
            MessageLevel::Fatal => "FATAL",
        }
    }

    /// `MessageLevel::takeFromLine`: our in-JVM helper prefixes its messages
    /// with `!![LEVEL]!`. On success the prefix is stripped from `line`.
    pub fn take_from_line(line: &mut String) -> MessageLevel {
        if let Some(rest) = line.strip_prefix("!![")
            && let Some((name, tail)) = rest.split_once("]!")
        {
            let level = MessageLevel::from_name(name);
            *line = tail.to_owned();
            return level;
        }
        MessageLevel::Unknown
    }

    /// `MessageLevel::takeFromLauncherLine`: lines from the launcher's own log
    /// (`12:34:56.789 LEVEL: message`) carry their level after the timestamp.
    /// On success the prefix is stripped from `line`.
    pub fn take_from_launcher_line(line: &mut String) -> MessageLevel {
        let prefix = line.chars().take_while(|c| c.is_ascii_digit() || c.is_whitespace() || *c == '.').count();
        if prefix == 0 {
            return MessageLevel::Unknown;
        }
        if let Some(endmark) = line.find(':') {
            let level = MessageLevel::from_name(&line[prefix..endmark]);
            *line = line[endmark + 2..].to_owned();
            return level;
        }
        MessageLevel::Unknown
    }
}

/// `LogParser::guessLevel` — level heuristics for plain-text game lines.
pub fn guess_level(line: &str, previous: MessageLevel) -> MessageLevel {
    use regex::Regex;
    use std::sync::LazyLock;
    // ^\[[^\]]+\] \[[^/]+/(?<level>[^\]]+)\]
    static LINE_WITH_LEVEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\[[^\]]+\] \[[^/]+/([^\]]+)\]").unwrap());
    if let Some(m) = LINE_WITH_LEVEL.captures(line) {
        // New style logs from log4j
        return MessageLevel::from_name(&m[1]);
    }
    // Old style forge logs
    let contains = |n: &str| line.contains(n);
    if contains("[INFO]") || contains("[CONFIG]") || contains("[FINE]") || contains("[FINER]") || contains("[FINEST]") {
        return MessageLevel::Info;
    }
    if contains("[SEVERE]") || contains("[STDERR]") {
        return MessageLevel::Error;
    }
    if contains("[WARNING]") {
        return MessageLevel::Warning;
    }
    if contains("[DEBUG]") {
        return MessageLevel::Debug;
    }
    if contains("Exception: ") || contains("Throwable: ") {
        return MessageLevel::Error;
    }
    if line.starts_with("Caused by: ") || line.starts_with("Exception in thread") {
        return MessageLevel::Error;
    }
    if contains("overwriting existing") {
        return MessageLevel::Fatal;
    }
    if line.starts_with('\t') || line.starts_with(' ') {
        return previous;
    }
    MessageLevel::Unknown
}

/// One parsed item: a log4j event, or plain text.
#[derive(Debug, Clone, PartialEq)]
pub enum ParsedItem {
    Entry(LogEntry),
    Plain(String),
}

/// `LogParser::LogEntry`.
#[derive(Debug, Clone, PartialEq)]
pub struct LogEntry {
    pub logger: String,
    pub level: MessageLevel,
    pub level_text: String,
    /// Milliseconds since the Unix epoch (log4j XMLLayout's `timestamp`).
    pub timestamp_ms: i64,
    pub thread: String,
    pub message: String,
}

impl LogEntry {
    /// The console line `LaunchTask::onLogLine` renders for an event:
    /// `[HH:mm:ss] [thread/LEVEL] [logger]: message`, local time.
    pub fn format(&self) -> String {
        let time = Local.timestamp_millis_opt(self.timestamp_ms).single().map(|t| t.format("%H:%M:%S").to_string()).unwrap_or_default();        format!("[{time}] [{}/{}] [{}]: {}", self.thread, self.level_text, self.logger, self.message)
    }
}

/// The buffered event that could not be parsed yet (kept verbatim, without the
/// whitespace that preceded it — see `LogParser::parseNext`'s scan path).
type Partial = String;

/// Port of `logs/LogParser.cpp`. Feed it whole lines; collect items until
/// `parse_available` returns (it stops at the next incomplete event).
#[derive(Debug, Default)]
pub struct LogParser {
    buffer: String,
    partial: Option<Partial>,
    /// Sticky error until the next `append_line`, mirroring `m_error` being
    /// checked (and returned) before every `parseNext`.
    error: Option<String>,
}

impl LogParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// `LogParser::appendLine`: pending partials are joined back with the `\n`
    /// the input lines were split on; plain lines just append.
    pub fn append_line(&mut self, line: &str) {
        if let Some(partial) = self.partial.take() {
            self.buffer = partial;
            self.buffer.push('\n');
        }
        self.buffer.push_str(line);
        self.error = None;
    }

    /// `LogParser::parseAvailable`. `Err` mirrors `getError()` having been set:
    /// Prism appends a `[Log4j Parse Error]` line and drops the batch.
    pub fn parse_available(&mut self) -> Result<Vec<ParsedItem>, String> {
        let mut items = Vec::new();
        loop {
            if let Some(err) = self.error.clone() {
                return Err(err);
            }
            match self.parse_next() {
                Ok(Some(ParsedNext::Item(item))) => items.push(item),
                Ok(Some(ParsedNext::Partial)) | Ok(None) => break,
                Err(e) => {
                    self.error = Some(e.clone());
                    return Err(e);
                }
            }
        }
        Ok(items)
    }

    fn parse_next(&mut self) -> Result<Option<ParsedNext>, String> {
        if self.buffer.is_empty() {
            return Ok(None);
        }
        if self.buffer.trim().is_empty() {
            let text = std::mem::take(&mut self.buffer);
            return Ok(Some(ParsedNext::Item(ParsedItem::Plain(text))));
        }

        // Check if the buffer is a complete log4j event (with only XML prolog
        // content before it — stray text makes the XML parse fail, like
        // QXmlStreamReader rejecting content ahead of the root element).
        if let Some(end) = complete_event_end(&self.buffer) {
            let entry = extract_event(&self.buffer[..end])?;
            self.buffer.drain(..end);
            return Ok(Some(ParsedNext::Item(ParsedItem::Entry(entry))));
        }

        // Incomplete event at the very start: hold the whole buffer.
        if is_potential_log4j_start(&self.buffer) {
            self.partial = Some(self.buffer.clone());
            return Ok(Some(ParsedNext::Partial));
        }

        // Scan for an event start further in: everything before it is plain
        // text (unless it is only whitespace, which is dropped).
        let mut start = 0;
        while let Some(pos) = self.buffer[start..].find('<') {
            let slice_start = start + pos;
            if is_potential_log4j_start(&self.buffer[slice_start..]) {
                if slice_start > 0 {
                    let text = self.buffer[..slice_start].to_owned();
                    self.buffer.drain(..slice_start);
                    if !text.trim().is_empty() {
                        return Ok(Some(ParsedNext::Item(ParsedItem::Plain(text))));
                    }
                }
                self.partial = Some(self.buffer.clone());
                return Ok(Some(ParsedNext::Partial));
            }
            start = slice_start + 1;
        }

        // No log4j anywhere: all plain text.
        let text = std::mem::take(&mut self.buffer);
        Ok(Some(ParsedNext::Item(ParsedItem::Plain(text))))
    }
}

enum ParsedNext {
    Item(ParsedItem),
    Partial,
}

/// `isPotentialLog4JStart`: the buffer begins `<log4j:event` (either exactly, or
/// followed by whitespace, `>` or `/` — `<log4j:eventually` is not one).
/// Case-insensitive, like `QString::startsWith(…, Qt::CaseInsensitive)`.
fn is_potential_log4j_start(buffer: &str) -> bool {
    const TARGET: &[u8] = b"<log4j:event";
    let b = buffer.as_bytes();
    if b.len() < TARGET.len() || !b[..TARGET.len()].eq_ignore_ascii_case(TARGET) {
        return false;
    }
    if b.len() == TARGET.len() {
        return true; // the name is complete, whatever follows is on the next line
    }
    let next = b[TARGET.len()];
    next.is_ascii_whitespace() || next == b'>' || next == b'/'
}

// ---------------------------------------------------------------------------
// Minimal XML scanning for log4j's XMLLayout output.
// ---------------------------------------------------------------------------

/// If `buf` starts (after XML prolog: whitespace, comments, declarations) with
/// a well-formed, complete `log4j:Event` element, return the byte offset just
/// past its closing tag. Stray text before the element disqualifies the buffer,
/// exactly like QXmlStreamReader rejecting content ahead of the root.
fn complete_event_end(buf: &str) -> Option<usize> {
    let pos = skip_prolog(buf)?;
    if buf[pos..].starts_with("</") {
        return None; // an end tag is not an event start
    }
    let (tag, after) = parse_start_tag(buf, pos)?;
    if !eq_ignore_case(&tag.name, "log4j:Event") {
        return None;
    }
    if tag.self_closing {
        return Some(after);
    }
    let mut pos = after;
    let mut depth = 1usize;
    while depth > 0 {
        let (token, end) = next_token(buf, pos)?;
        match token {
            Token::Start(tag) => {
                depth += 1;
                if tag.self_closing {
                    depth -= 1;
                }
            }
            Token::End(_) => depth -= 1,
            Token::Chars | Token::CData | Token::Comment | Token::Decl => {}
        }
        pos = end;
    }
    Some(pos)
}

fn extract_event(buf: &str) -> Result<LogEntry, String> {
    let pos = skip_prolog(buf).expect("checked by complete_event_end");
    let (tag, mut pos) = {
        let (tag, after) = parse_start_tag(buf, pos).expect("checked by complete_event_end");
        debug_assert!(eq_ignore_case(&tag.name, "log4j:Event") && !tag.self_closing);
        (tag, after)
    };

    let mut logger = String::new();
    let mut timestamp_ms = 0i64;
    let mut level = MessageLevel::Unknown;
    let mut level_text = String::new();
    let mut thread = String::new();

    for attr in &tag.attributes {
        match attr.name.as_str() {
            "logger" => logger = attr.value.trim().to_owned(),
            "timestamp" => {
                let v = attr.value.trim();
                if v.is_empty() {
                    return Err("log4j:Event Missing required attribute: timestamp".into());
                }
                // QString::toLongLong: leading digits, rest ignored, failure → 0.
                timestamp_ms = leading_llong(v);
            }
            "level" => {
                level_text = attr.value.trim().to_owned();
                level = MessageLevel::from_name(&level_text);
            }
            "thread" => thread = attr.value.trim().to_owned(),
            _ => {}
        }
    }
    if logger.is_empty() {
        return Err("log4j:Event Missing required attribute: logger".into());
    }

    // Child elements until the event's end tag; `log4j:Message`'s character
    // data becomes the message.
    let mut message = String::new();
    let mut found_message = false;
    while pos < buf.len() {
        let (token, after) = next_token(buf, pos).ok_or("log4j parse error")?;
        match token {
            Token::Start(t) => {
                if eq_ignore_case(&t.name, "log4j:Message") {
                    if t.self_closing {
                        found_message = true;
                        pos = after;
                        continue;
                    }
                    let (text, msg_end) = read_text_element(buf, after, &t.name)?;
                    message.push_str(&text);
                    found_message = true;
                    pos = msg_end;
                    continue;
                }
                pos = after;
            }
            Token::End(name) if eq_ignore_case(&name, "log4j:Event") => break,
            Token::End(_) | Token::Chars | Token::CData | Token::Comment | Token::Decl => pos = after,
        }
    }
    if !found_message {
        return Err("log4j:Event Missing required attribute: message".into());
    }
    Ok(LogEntry { logger, level, level_text, timestamp_ms, thread, message })
}

/// Character data of an element whose start tag was already consumed:
/// everything up to its end tag, with entities decoded. CDATA sections
/// contribute their *content* (QXmlStreamReader::text() strips the
/// `<![CDATA[` / `]]>` markers).
fn read_text_element(buf: &str, mut pos: usize, element: &str) -> Result<(String, usize), String> {
    let mut text = String::new();
    while pos < buf.len() {
        let (token, after) = next_token(buf, pos).ok_or("log4j parse error")?;
        match token {
            Token::Chars => text.push_str(&decode_entities(buf_char_slice(buf, pos, after))),
            Token::CData => text.push_str(cdata_content(buf, pos, after)),
            Token::End(name) if eq_ignore_case(&name, element) => return Ok((text, after)),
            Token::Start(t) if t.self_closing => {}
            Token::Start(_) => return Err("log4j parse error".into()),
            Token::End(_) => {}
            Token::Comment | Token::Decl => {}
        }
        pos = after;
    }
    Err("log4j parse error".into())
}

/// The content between `<![CDATA[` and `]]>` of the section spanning
/// `buf[start..end]`.
fn cdata_content(buf: &str, start: usize, end: usize) -> &str {
    &buf[start + "<![CDATA[".len()..end - "]]>".len()]
}

#[derive(Debug)]
enum Token {
    Start(Tag),
    End(String),
    Chars,
    CData,
    Comment,
    Decl,
}

#[derive(Debug)]
struct Tag {
    name: String,
    attributes: Vec<Attribute>,
    self_closing: bool,
}

#[derive(Debug)]
struct Attribute {
    name: String,
    value: String,
}

/// The next token starting at `pos`; `Ok`'s usize is the offset past it.
fn next_token(buf: &str, pos: usize) -> Option<(Token, usize)> {
    let b = buf.as_bytes();
    if pos >= b.len() {
        return None;
    }
    if b[pos] == b'<' {
        if buf[pos..].starts_with("<![CDATA[") {
            let end = buf[pos..].find("]]>").map(|i| pos + i + 3)?;
            return Some((Token::CData, end));
        }
        if buf[pos..].starts_with("<!--") {
            let end = buf[pos..].find("-->").map(|i| pos + i + 3)?;
            return Some((Token::Comment, end));
        }
        if buf[pos..].starts_with("<?") {
            let end = buf[pos..].find("?>").map(|i| pos + i + 3)?;
            return Some((Token::Decl, end));
        }
        if buf[pos..].starts_with("</") {
            let gt = buf[pos..].find('>')?;
            let name = buf[pos + 2..pos + gt].trim().to_owned();
            return Some((Token::End(name), pos + gt + 1));
        }
        let tag = parse_tag(buf, pos)?;
        let end = pos + buf[pos..].find('>')? + 1;
        return Some((Token::Start(tag), end));
    }
    let next = buf[pos..].find('<').map(|i| pos + i).unwrap_or(buf.len());
    Some((Token::Chars, next.max(pos + 1)))
}

/// Skip XML prolog content (whitespace, comments, declarations); returns the
/// offset of the first `<`, or `None` if other text appears first.
fn skip_prolog(buf: &str) -> Option<usize> {
    let b = buf.as_bytes();
    let mut pos = 0;
    loop {
        while pos < b.len() && b[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= b.len() {
            return None;
        }
        if buf[pos..].starts_with("<!--") {
            pos = buf[pos..].find("-->").map(|i| pos + i + 3)?;
            continue;
        }
        if buf[pos..].starts_with("<?") {
            pos = buf[pos..].find("?>").map(|i| pos + i + 3)?;
            continue;
        }
        if buf[pos..].starts_with("<!") {
            // DOCTYPE and friends: skip to the matching '>'.
            pos = buf[pos..].find('>').map(|i| pos + i + 1)?;
            continue;
        }
        if b[pos] == b'<' {
            return Some(pos);
        }
        return None; // stray text: not an XML document root
    }
}

/// Parse the start tag at `pos` (`pos` must be its `<`); returns the tag and
/// the offset past its `>`.
fn parse_start_tag(buf: &str, pos: usize) -> Option<(Tag, usize)> {
    let tag = parse_tag(buf, pos)?;
    let gt = buf[pos..].find('>')?;
    Some((tag, pos + gt + 1))
}

fn parse_tag(buf: &str, pos: usize) -> Option<Tag> {
    debug_assert!(buf.as_bytes().get(pos) == Some(&b'<'));
    let gt = buf[pos..].find('>')?;
    let inner = &buf[pos + 1..pos + gt];
    let self_closing = inner.ends_with('/');
    let inner = inner.strip_suffix('/').unwrap_or(inner);
    let mut parts = inner.split_ascii_whitespace();
    let name = parts.next()?.to_owned();
    let mut attributes = Vec::new();
    let rest = inner[name.len()..].trim_start();
    if !rest.is_empty() {
        attributes = parse_attributes(rest)?;
    }
    Some(Tag { name, attributes, self_closing })
}

/// `name="value"` / `name='value'` pairs, entities decoded like QXmlStreamReader.
fn parse_attributes(s: &str) -> Option<Vec<Attribute>> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let name_start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' {
            i += 1;
        }
        let name = &s[name_start..i];
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] != b'=' {
            return None;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || (b[i] != b'"' && b[i] != b'\'') {
            return None;
        }
        let quote = b[i];
        i += 1;
        let value_start = i;
        while i < b.len() && b[i] != quote {
            i += 1;
        }
        if i >= b.len() {
            return None;
        }
        let value = decode_entities(&s[value_start..i]);
        i += 1;
        out.push(Attribute { name: name.to_owned(), value });
    }
    Some(out)
}

fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn leading_llong(v: &str) -> i64 {
    let digits = v.chars().take_while(char::is_ascii_digit).count();
    v[..digits].parse().unwrap_or(0)
}

fn buf_char_slice(buf: &str, start: usize, end: usize) -> &str {
    &buf[start..end]
}

/// The five XML entities plus numeric character references.
fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'&'
            && let Some(semi) = s[i..].find(';').map(|k| i + k)
            && let Some(c) = entity_char(&s[i + 1..semi])
        {
            out.push(c);
            i = semi + 1;
            continue;
        }
        // Advance one full UTF-8 character.
        let ch_len = utf8_len(b[i]);
        out.push_str(&s[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// The character an XML entity reference names, if it is one.
fn entity_char(name: &str) -> Option<char> {
    match name {
        "lt" => Some('<'),
        "gt" => Some('>'),
        "amp" => Some('&'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            } else {
                name.strip_prefix('#').and_then(|dec| dec.parse::<u32>().ok()).and_then(char::from_u32)
            }
        }
    }
}

fn utf8_len(byte: u8) -> usize {
    if byte < 0x80 {
        1
    } else if byte < 0xE0 {
        2
    } else if byte < 0xF0 {
        3
    } else {
        4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels_of(lines: &[&str]) -> Vec<(MessageLevel, String)> {
        let mut parser = LogParser::new();
        let mut out = Vec::new();
        let mut last = MessageLevel::Unknown;
        for line in lines {
            parser.append_line(line);
            for item in parser.parse_available().unwrap() {
                match item {
                    ParsedItem::Entry(e) => {
                        out.push((e.level, e.format()));
                        last = e.level;
                    }
                    ParsedItem::Plain(msg) => {
                        let mut m = msg.clone();
                        let level = if msg.starts_with("!![") {
                            let l = MessageLevel::take_from_line(&mut m);
                            if l == MessageLevel::Unknown { guess_level(&m, last) } else { l }
                        } else {
                            guess_level(&m, last)
                        };
                        out.push((level, m));
                        last = level;
                    }
                }
            }
        }
        out
    }

    #[test]
    fn guess_level_timestamp_formats() {
        // Port of XmlLogParseTest::guessLevel_timestampFormats.
        assert_eq!(guess_level("[21:16:07] [Server thread/WARN]: short timestamp", MessageLevel::Unknown), MessageLevel::Warning);
        assert_eq!(
            guess_level("[23Jul2026 18:12:07.877] [main/WARN] [Sodium-Workarounds/]: date and millis timestamp", MessageLevel::Unknown),
            MessageLevel::Warning
        );
        assert_eq!(
            guess_level(
                "[25Jul2026 14:10:58.723] [main/ERROR] [net.minecraftforge.fml.loading.moddiscovery.ModFileParser/LOADING]: error",
                MessageLevel::Unknown
            ),
            MessageLevel::Error
        );
    }

    #[test]
    fn parse_event_timestamp() {
        // Port of XmlLogParseTest::parseEventTimestamp: milliseconds survive
        // exactly (two events two seconds apart). Note: the 12.0.0 tag's copy
        // of this test omits the second event's <log4j:Message> line — a bug
        // fixed on Prism's develop branch; without it the parser (correctly)
        // reports "Missing required attribute: message" instead of an entry,
        // verified by compiling the real LogParser.cpp.
        let lines = [
            r#"  <log4j:Event logger="com.mojang.datafixers.DataFixerBuilder" timestamp="1745005148589" level="INFO" thread="Datafixer Bootstrap">"#,
            r#"    <log4j:Message><![CDATA[263 Datafixer optimizations took 906 milliseconds]]></log4j:Message>"#,
            r#"  </log4j:Event>"#,
            r#"  <log4j:Event logger="com.mojang.authlib.yggdrasil.YggdrasilAuthenticationService" timestamp="1745005150587" level="INFO" thread="Render thread">"#,
            r#"    <log4j:Message><![CDATA[Environment: Environment[sessionHost=https://sessionserver.mojang.com, servicesHost=https://api.minecraftservices.com, name=PROD]]]></log4j:Message>"#,
            r#"  </log4j:Event>"#,
        ];
        let mut parser = LogParser::new();
        let mut timestamps = Vec::new();
        for line in lines {
            parser.append_line(line);
            for item in parser.parse_available().unwrap() {
                if let ParsedItem::Entry(e) = item {
                    timestamps.push(e.timestamp_ms);
                }
            }
        }
        assert_eq!(timestamps, vec![1745005148589, 1745005150587]);
        assert_eq!(timestamps[1] - timestamps[0], 1998);
    }

    #[test]
    fn parse_angle_brackets() {
        // Port of XmlLogParseTest::parseAngleBrackets: text that merely looks
        // like an event must not be held back; real events must be.
        let cases: Vec<(&[&str], Vec<&str>)> = vec![
            (&["[21:16:07] [Render thread/INFO]: happy >w<", "[21:16:08] [Render thread/INFO]: unrelated"],
             vec!["[21:16:07] [Render thread/INFO]: happy >w<", "[21:16:08] [Render thread/INFO]: unrelated"]),
            (&["generics are <log", "unrelated"], vec!["generics are <log", "unrelated"]),
            (&["<", "unrelated"], vec!["<", "unrelated"]),
            (&["<html>", "unrelated"], vec!["<html>", "unrelated"]),
            (&["talking about <log4j:eventually", "unrelated"], vec!["talking about <log4j:eventually", "unrelated"]),
            (&[
                r#"  <log4j:Event logger="fqq" timestamp="1745005150596" level="INFO" thread="Render thread">"#,
                r#"    <log4j:Message><![CDATA[Setting user: Ryexandrite]]></log4j:Message>"#,
                r#"  </log4j:Event>"#,
            ], vec!["Setting user: Ryexandrite"]),
            (&[
                r#"  <log4j:Event"#,
                r#"      logger="fqq" timestamp="1745005150596" level="INFO" thread="Render thread">"#,
                r#"    <log4j:Message><![CDATA[Setting user: Ryexandrite]]></log4j:Message>"#,
                r#"  </log4j:Event>"#,
            ], vec!["Setting user: Ryexandrite"]),
            (&[
                r#"stray output <log4j:Event logger="fqq" timestamp="1745005150596" level="INFO" thread="Render thread"><log4j:Message><![CDATA[Setting user: Ryexandrite]]></log4j:Message></log4j:Event>"#,
            ], vec!["stray output ", "Setting user: Ryexandrite"]),
        ];
        for (lines, expected) in cases {
            let mut parser = LogParser::new();
            let mut messages = Vec::new();
            for line in lines {
                parser.append_line(line);
                for item in parser.parse_available().unwrap() {
                    match item {
                        ParsedItem::Entry(e) => messages.push(e.message),
                        ParsedItem::Plain(m) => messages.push(m),
                    }
                }
            }
            assert_eq!(messages, expected, "lines: {lines:?}");
        }
    }

    #[test]
    fn take_from_line_and_launcher_line() {
        let mut line = "!![ERROR]!game says no".to_owned();
        assert_eq!(MessageLevel::take_from_line(&mut line), MessageLevel::Error);
        assert_eq!(line, "game says no");
        let mut line = "no prefix".to_owned();
        assert_eq!(MessageLevel::take_from_line(&mut line), MessageLevel::Unknown);
        assert_eq!(line, "no prefix");
        let mut line = "     0.123 Info: Loading logging rules".to_owned();
        assert_eq!(MessageLevel::take_from_launcher_line(&mut line), MessageLevel::Info);
        assert_eq!(line, "Loading logging rules");
        let mut line = "12:34:56.789 WARNING: something".to_owned();
        // The launcher-log format has no ':' in its timestamp; a colon there
        // stops the prefix scan early and the level name is empty → Unknown,
        // exactly like the C++ (startMark sits on the first ':').
        assert_eq!(MessageLevel::take_from_launcher_line(&mut line), MessageLevel::Unknown);
        assert_eq!(MessageLevel::from_name("warn"), MessageLevel::Warning);
        assert_eq!(MessageLevel::from_name("CRITICAL"), MessageLevel::Error);
        assert_eq!(MessageLevel::from_name("STDOUT"), MessageLevel::Unknown);
    }

    #[test]
    fn guess_level_old_forge_and_exceptions() {
        assert_eq!(guess_level("foo [INFO] bar", MessageLevel::Unknown), MessageLevel::Info);
        assert_eq!(guess_level("java.io.IOException: boom", MessageLevel::Unknown), MessageLevel::Error);
        assert_eq!(guess_level("Caused by: java.lang.Error", MessageLevel::Unknown), MessageLevel::Error);
        assert_eq!(guess_level("Exception in thread \"main\"", MessageLevel::Unknown), MessageLevel::Error);
        assert_eq!(guess_level("overwriting existing file", MessageLevel::Unknown), MessageLevel::Fatal);
        assert_eq!(guess_level("\tat foo.bar(Baz.java:1)", MessageLevel::Error), MessageLevel::Error);
        assert_eq!(guess_level("plain line", MessageLevel::Unknown), MessageLevel::Unknown);
    }

    #[test]
    fn event_with_entities_in_message() {
        // CDATA content is literal: entities inside are NOT decoded (neither
        // by the XML spec nor by QXmlStreamReader::text()). Entities in
        // ordinary character data are decoded.
        let lines = [
            r#"<log4j:Event logger="x" timestamp="1" level="INFO" thread="t">"#,
            r#"  <log4j:Message><![CDATA[a &amp; b &#65;]]></log4j:Message>"#,
            r#"</log4j:Event>"#,
        ];
        let mut parser = LogParser::new();
        for line in lines {
            parser.append_line(line);
        }
        let items = parser.parse_available().unwrap();
        match &items[0] {
            ParsedItem::Entry(e) => assert_eq!(e.message, "a &amp; b &#65;"),
            ParsedItem::Plain(_) => panic!("expected entry"),
        }

        let lines = [
            r#"<log4j:Event logger="x" timestamp="1" level="INFO" thread="t">"#,
            r#"  <log4j:Message>a &amp; b &#65; &lt;tag&gt;</log4j:Message>"#,
            r#"</log4j:Event>"#,
        ];
        let mut parser = LogParser::new();
        for line in lines {
            parser.append_line(line);
        }
        let items = parser.parse_available().unwrap();
        match &items[0] {
            ParsedItem::Entry(e) => {
                assert_eq!(e.message, "a & b A <tag>");
                assert_eq!(e.logger, "x");
                assert_eq!(e.thread, "t");
            }
            ParsedItem::Plain(_) => panic!("expected entry"),
        }
    }

    #[test]
    fn missing_message_is_an_error() {
        let lines = [
            r#"<log4j:Event logger="x" timestamp="1" level="INFO" thread="t">"#,
            r#"</log4j:Event>"#,
        ];
        let mut parser = LogParser::new();
        for line in lines {
            parser.append_line(line);
        }
        let err = parser.parse_available().unwrap_err();
        assert!(err.contains("Missing required attribute: message"), "{err}");
    }

    #[test]
    fn levels_of_helper_matches_take_from_line_flow() {
        let out = levels_of(&["!![WARNING]!careful", "next"]);
        assert_eq!(out[0].0, MessageLevel::Warning);
        assert_eq!(out[0].1, "careful");
    }
}
