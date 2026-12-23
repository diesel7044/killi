const MAX_TAG: usize = 4096;
const DATA_BUDGET: usize = 1024 * 1024;
const SCRIPT_PROBE: usize = 40;

pub(super) async fn read_html(
    mut response: reqwest::Response,
    cap: usize,
) -> reqwest::Result<String> {
    let mut filter = Filter::new(cap);
    while let Some(chunk) = response.chunk().await? {
        filter.feed(&chunk);
        if filter.truncated {
            break;
        }
    }
    Ok(filter.finish())
}

#[cfg(test)]
pub(crate) fn strip(html: &str, cap: usize) -> String {
    let mut filter = Filter::new(cap);
    filter.feed(html.as_bytes());
    filter.finish()
}

struct Filter {
    out: Vec<u8>,
    cap: usize,
    data: usize,
    truncated: bool,
    state: State,
}

enum State {
    Text,
    Tag(Tag),
    Comment {
        matched: usize,
    },
    Drop {
        pattern: &'static [u8],
        matched: usize,
    },
    Script(Script),
    Close,
}

struct Tag {
    buf: Vec<u8>,
    quote: Option<u8>,
    probe: Vec<u8>,
    probing: bool,
    skipping: bool,
    over: bool,
}

struct Script {
    open: Vec<u8>,
    keep: Option<bool>,
    probe: Vec<u8>,
    matched: usize,
}

impl Filter {
    fn new(cap: usize) -> Self {
        Self {
            out: Vec::new(),
            cap,
            data: 0,
            truncated: false,
            state: State::Text,
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if self.truncated {
                break;
            }
            let state = std::mem::replace(&mut self.state, State::Text);
            self.state = self.step(state, byte);
        }
    }

    fn finish(self) -> String {
        match String::from_utf8(self.out) {
            Ok(text) => text,
            Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        if self.truncated {
            return;
        }
        let room = self.cap.saturating_sub(self.out.len());
        let take = bytes.len().min(room);
        self.out.extend_from_slice(&bytes[..take]);
        if take < bytes.len() {
            self.truncated = true;
        }
    }

    fn push_data(&mut self, bytes: &[u8]) {
        let room = DATA_BUDGET.saturating_sub(self.data);
        let take = bytes.len().min(room);
        if take == 0 {
            return;
        }
        self.data += take;
        self.push(&bytes[..take]);
    }

    fn step(&mut self, state: State, byte: u8) -> State {
        match state {
            State::Text => {
                if byte == b'<' {
                    State::Tag(Tag {
                        buf: vec![b'<'],
                        quote: None,
                        probe: Vec::new(),
                        probing: false,
                        skipping: false,
                        over: false,
                    })
                } else {
                    self.push(&[byte]);
                    State::Text
                }
            }
            State::Tag(mut tag) => {
                if tag.buf.len() == 1
                    && tag.quote.is_none()
                    && !(byte.is_ascii_alphabetic() || matches!(byte, b'/' | b'!' | b'?'))
                {
                    self.push(b"<");
                    return self.step(State::Text, byte);
                }
                if let Some(quote) = tag.quote {
                    if tag.skipping {
                        if byte == quote {
                            tag.quote = None;
                            tag.skipping = false;
                            tag.buf.push(quote);
                        }
                    } else if tag.probing {
                        tag.probe.push(byte);
                        if byte == quote {
                            tag.quote = None;
                            tag.probing = false;
                            if tag.probe.starts_with(b"data:") {
                                tag.buf.push(quote);
                            } else {
                                tag.buf.extend_from_slice(&tag.probe);
                            }
                            tag.probe.clear();
                        } else if tag.probe.len() >= 5 {
                            tag.probing = false;
                            if tag.probe.starts_with(b"data:") {
                                tag.skipping = true;
                            } else {
                                tag.buf.extend_from_slice(&tag.probe);
                            }
                            tag.probe.clear();
                        }
                    } else if byte == quote {
                        tag.quote = None;
                        tag.buf.push(byte);
                    } else {
                        tag.buf.push(byte);
                    }
                } else if byte == b'"' || byte == b'\'' {
                    tag.quote = Some(byte);
                    tag.probing = true;
                    tag.probe.clear();
                    tag.buf.push(byte);
                } else if byte == b'>' {
                    return self.on_tag(tag);
                } else if !tag.over {
                    tag.buf.push(byte);
                    if tag.buf.len() > MAX_TAG {
                        tag.over = true;
                    }
                }
                State::Tag(tag)
            }
            State::Comment { matched } => {
                let matched = advance(matched, b"-->", byte);
                if matched == 3 {
                    State::Text
                } else {
                    State::Comment { matched }
                }
            }
            State::Drop { pattern, matched } => {
                let matched = advance(matched, pattern, byte);
                if matched == pattern.len() {
                    State::Close
                } else {
                    State::Drop { pattern, matched }
                }
            }
            State::Script(mut script) => {
                let matched = advance(script.matched, b"</script", byte);
                if matched == 8 {
                    if script.keep == Some(true) {
                        let tail = self.out.len().saturating_sub(7);
                        if self.out.len() >= 7 && self.out[tail..].eq_ignore_ascii_case(b"</scrip")
                        {
                            self.out.truncate(tail);
                        }
                        self.push(b"</script>");
                    }
                    return State::Close;
                }
                script.matched = matched;
                match script.keep {
                    None => {
                        script.probe.push(byte);
                        let head = script
                            .probe
                            .iter()
                            .position(|b| !b.is_ascii_whitespace())
                            .unwrap_or(0);
                        let decide = script.probe.len() >= SCRIPT_PROBE || byte == b'\n';
                        if decide {
                            let head = &script.probe[head..];
                            let keep = head.starts_with(b"self.__next_f")
                                || head.starts_with(b"window.__NUXT__")
                                || head.starts_with(b"__NUXT__")
                                || head.starts_with(b"window.__INITIAL_STATE__");
                            script.keep = Some(keep);
                            if keep {
                                let open = std::mem::take(&mut script.open);
                                self.push(&open);
                                let probe = std::mem::take(&mut script.probe);
                                self.push_data(&probe);
                            }
                        }
                    }
                    Some(true) => self.push_data(&[byte]),
                    Some(false) => {}
                }
                State::Script(script)
            }
            State::Close => {
                if byte == b'>' {
                    State::Text
                } else {
                    State::Close
                }
            }
        }
    }

    fn on_tag(&mut self, mut tag: Tag) -> State {
        if tag.buf.is_empty() {
            return State::Text;
        }
        tag.buf.push(b'>');
        if tag.buf.starts_with(b"<!--") {
            let mut matched = 0;
            for &byte in &tag.buf[4..] {
                matched = advance(matched, b"-->", byte);
                if matched == 3 {
                    return State::Text;
                }
            }
            return State::Comment { matched };
        }
        let lower = tag.buf.to_ascii_lowercase();
        let name = tag_name(&lower).to_vec();
        let closing = lower.get(1) == Some(&b'/');
        if !closing && name == b"script" {
            let self_closing = lower.ends_with(b"/>");
            let data = lower.windows(21).any(|w| w == b"application/ld+json")
                || lower.windows(15).any(|w| w == b"id=\"__next_data")
                || lower.windows(15).any(|w| w == b"id='__next_data")
                || lower.windows(11).any(|w| w == b"type=json");
            if self_closing {
                if data {
                    self.push(&tag.buf);
                }
                return State::Text;
            }
            return State::Script(Script {
                open: if data {
                    self.push(&tag.buf);
                    Vec::new()
                } else {
                    tag.buf
                },
                keep: if data { Some(true) } else { None },
                probe: Vec::new(),
                matched: 0,
            });
        }
        if !closing && (name == b"style" || name == b"svg") {
            let pattern: &'static [u8] = if name == b"style" {
                b"</style"
            } else {
                b"</svg"
            };
            return State::Drop {
                pattern,
                matched: 0,
            };
        }
        self.push(&tag.buf);
        State::Text
    }
}

fn tag_name(tag: &[u8]) -> &[u8] {
    let mut start = 1;
    if tag.get(start) == Some(&b'/') {
        start += 1;
    }
    let mut end = start;
    while end < tag.len()
        && (tag[end].is_ascii_alphanumeric()
            || tag[end] == b'-'
            || tag[end] == b':'
            || tag[end] == b'!')
    {
        end += 1;
    }
    &tag[start..end]
}

fn advance(matched: usize, pattern: &[u8], byte: u8) -> usize {
    let byte = byte.to_ascii_lowercase();
    if matched > 0 && matched < pattern.len() && byte == pattern[matched] {
        matched + 1
    } else if byte == pattern[0] {
        1
    } else {
        0
    }
}
