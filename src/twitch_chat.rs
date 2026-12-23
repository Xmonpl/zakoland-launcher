//! Read-only Twitch chat over IRC. Twitch lets anonymous `justinfan` users read any channel without an account.
use crate::{
    emotes::{self, Names},
    net::api_agent,
    ui_kit::{GOLD, TEXT},
};
use gpui::{
    App, ElementId, FontWeight, HighlightStyle, Hsla, IntoElement, ListAlignment, ListState, ObjectFit, RenderImage,
    SharedString, StyledText, div, img, prelude::*, px, rgb,
};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Weak, mpsc};
use std::time::Duration;

const HOST: &str = "irc.chat.twitch.tv";
/// Older messages leave the list.
const KEPT: usize = 150;
/// With this many emotes loaded the unused ones are freed; if all are in use, new ones stay as text.
const PICTURES: usize = 150;
const EMOTE_HEIGHT: f32 = 28.;

#[derive(Debug, PartialEq)]
struct Message {
    id: String,
    login: String,
    name: String,
    color: Option<u32>,
    text: String,
    /// Twitch's own emotes: position of the first character -> address of the picture.
    emotes: HashMap<usize, String>,
    /// Words with the address of their emote; empty when the message has none.
    words: Vec<(String, Option<String>)>,
}

impl Message {
    fn find_emotes(&mut self, names: &Names) {
        let mut at = 0;
        self.words.clear();
        for word in self.text.split(' ') {
            let emote = self.emotes.get(&at).or_else(|| names.get(word)).cloned();
            at += word.chars().count() + 1;
            if !word.is_empty() {
                self.words.push((word.into(), emote));
            }
        }
        if self.pictures().next().is_none() {
            self.words.clear();
        }
    }

    fn pictures(&self) -> impl Iterator<Item = &String> {
        self.words.iter().filter_map(|(_, emote)| emote.as_ref())
    }
}

/// Reads the tag `25:0-4,12-16/1902:6-10`.
fn twitch_emotes(tag: &str) -> HashMap<usize, String> {
    let mut emotes = HashMap::new();
    for (id, places) in tag.split('/').filter_map(|e| e.split_once(':')) {
        let Some(url) = emotes::twitch(id) else { continue };
        for start in places.split(',').filter_map(|p| p.split_once('-')?.0.parse().ok()) {
            emotes.insert(start, url.clone());
        }
    }
    emotes
}

#[derive(Debug, PartialEq)]
enum Event {
    Message(Message),
    /// A moderator removed one message.
    Delete(String),
    /// A moderator removed everything one viewer wrote, or the whole chat.
    Clear(Option<String>),
    /// Twitch's number of this channel, which the emote services ask for.
    Room(String),
    Names(Names),
    Picture(String, Arc<RenderImage>),
}

fn parse(line: &str) -> Option<Event> {
    let (tags, rest) = line.strip_prefix('@')?.split_once(" :")?;
    let tag = |name: &str| {
        tags.split(';').find_map(|t| t.split_once('=').filter(|(k, _)| *k == name)).map(|(_, v)| v).filter(|v| !v.is_empty())
    };
    let (head, text) = rest.split_once(" :").map_or((rest, None), |(head, text)| (head, Some(text)));
    let mut words = head.split(' ');
    let sender = words.next()?;
    match words.next()? {
        "PRIVMSG" => {
            let login = sender.split('!').next()?;
            let text = text?;
            // "/me" messages come as \x01ACTION text\x01
            let text = text.strip_prefix("\u{1}ACTION ").map_or(text, |t| t.trim_end_matches('\u{1}'));
            Some(Event::Message(Message {
                id: tag("id")?.into(),
                login: login.into(),
                name: tag("display-name").unwrap_or(login).into(),
                color: tag("color").and_then(|c| u32::from_str_radix(c.strip_prefix('#')?, 16).ok()),
                text: text.into(),
                emotes: tag("emotes").map(twitch_emotes).unwrap_or_default(),
                words: Vec::new(),
            }))
        }
        "CLEARMSG" => Some(Event::Delete(tag("target-msg-id")?.into())),
        "ROOMSTATE" => Some(Event::Room(tag("room-id").filter(|id| emotes::valid_id(id))?.into())),
        "CLEARCHAT" => Some(Event::Clear(text.map(str::to_string))),
        _ => None,
    }
}

/// Reads one connection until it breaks or the chat is closed.
fn read(login: &str, open: &Weak<()>, events: &mpsc::Sender<Event>) -> anyhow::Result<()> {
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() })
        .with_no_client_auth();
    let address = (HOST, 6697).to_socket_addrs()?.next().ok_or_else(|| anyhow::anyhow!("Brak adresu czatu"))?;
    let socket = TcpStream::connect_timeout(&address, Duration::from_secs(10))?;
    // A short timeout lets a silent chat notice that it was closed.
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    socket.set_write_timeout(Some(Duration::from_secs(10)))?;
    let client = rustls::ClientConnection::new(Arc::new(config), HOST.try_into()?)?;
    let mut stream = BufReader::new(rustls::StreamOwned::new(client, socket));
    let nick = rand::random::<u16>();
    write!(
        stream.get_mut(),
        "CAP REQ :twitch.tv/tags twitch.tv/commands\r\nNICK justinfan{nick}\r\nJOIN #{}\r\n",
        login.to_ascii_lowercase()
    )?;
    let mut line = Vec::new();
    while open.strong_count() > 0 {
        match stream.read_until(b'\n', &mut line) {
            Ok(0) => anyhow::bail!("Czat rozłączony"),
            Ok(_) => {}
            // read_until keeps the part it already has in `line`
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(e) => return Err(e.into()),
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end();
        if let Some(server) = text.strip_prefix("PING") {
            write!(stream.get_mut(), "PONG{server}\r\n")?;
        } else if let Some(event) = parse(text) {
            events.send(event)?;
        }
        line.clear();
    }
    Ok(())
}

pub(crate) struct Chat {
    events: mpsc::Receiver<Event>,
    sender: mpsc::Sender<Event>,
    room: Option<String>,
    names: Names,
    /// Addresses for the thread that loads pictures; it ends when this is dropped.
    wanted: mpsc::Sender<String>,
    /// Without a picture: still loading, or it failed.
    pictures: HashMap<String, Option<Arc<RenderImage>>>,
    messages: Vec<Message>,
    pub list: ListState,
    /// The reading thread ends when this is dropped.
    open: Arc<()>,
}

impl Chat {
    pub fn open(login: &str) -> Self {
        let (wanted, addresses) = mpsc::channel::<String>();
        let chat = Self::new(wanted);
        let (sender, open, login) = (chat.sender.clone(), Arc::downgrade(&chat.open), login.to_string());
        std::thread::spawn(move || {
            while open.strong_count() > 0 {
                let _ = read(&login, &open, &sender);
                std::thread::sleep(Duration::from_secs(5));
            }
        });
        let sender = chat.sender.clone();
        std::thread::spawn(move || {
            let agent = api_agent(10); // one agent keeps the connections open
            for url in addresses {
                let Some(picture) = emotes::picture(&agent, &url) else { continue };
                if sender.send(Event::Picture(url, picture)).is_err() {
                    return;
                }
            }
        });
        chat
    }

    fn new(wanted: mpsc::Sender<String>) -> Self {
        let (sender, events) = mpsc::channel();
        Chat {
            events,
            sender,
            room: None,
            names: Names::new(),
            wanted,
            pictures: HashMap::new(),
            messages: Vec::new(),
            list: ListState::new(0, ListAlignment::Bottom, px(200.)),
            open: Arc::new(()),
        }
    }

    /// Takes what arrived since the last call; true when the list changed.
    pub fn update(&mut self, cx: &mut App) -> bool {
        let mut changed = false;
        while let Ok(event) = self.events.try_recv() {
            changed = true;
            self.apply(event);
        }
        if changed && self.pictures.len() >= PICTURES {
            let used: HashSet<_> = self.messages.iter().flat_map(Message::pictures).collect();
            self.pictures.retain(|url, picture| {
                let keep = used.contains(url);
                if let Some(picture) = picture.take_if(|_| !keep) {
                    cx.drop_image(picture, None);
                }
                keep
            });
        }
        changed
    }

    /// GPUI keeps drawn pictures on the graphics card until they are dropped.
    pub fn close(self, cx: &mut App) {
        for picture in self.pictures.into_values().flatten() {
            cx.drop_image(picture, None);
        }
    }

    fn apply(&mut self, event: Event) {
        match event {
            Event::Message(mut message) => {
                message.find_emotes(&self.names);
                self.list.splice(self.messages.len()..self.messages.len(), 1);
                self.messages.push(message);
                if self.messages.len() > KEPT {
                    self.remove(|i, _| i == 0);
                }
                self.load_pictures(self.messages.len() - 1);
            }
            Event::Delete(id) => self.remove(|_, m| m.id == id),
            Event::Clear(login) => self.remove(|_, m| login.as_ref().is_none_or(|l| *l == m.login)),
            Event::Room(room) => {
                // Twitch repeats it with every change of the chat's settings.
                if self.room.is_none() {
                    self.room = Some(room.clone());
                    let sender = self.sender.clone();
                    std::thread::spawn(move || sender.send(Event::Names(emotes::load(&room))));
                }
            }
            Event::Names(names) => {
                self.names = names;
                self.messages.iter_mut().for_each(|m| m.find_emotes(&self.names));
                self.load_pictures(0);
            }
            Event::Picture(url, picture) => {
                if let Some(place) = self.pictures.get_mut(&url) {
                    *place = Some(picture);
                }
            }
        }
    }

    /// Asks for the emotes of the messages from `first` on.
    fn load_pictures(&mut self, first: usize) {
        for url in self.messages[first..].iter().flat_map(Message::pictures) {
            if self.pictures.len() < PICTURES && !self.pictures.contains_key(url) {
                self.pictures.insert(url.clone(), None);
                let _ = self.wanted.send(url.clone());
            }
        }
    }

    fn remove(&mut self, gone: impl Fn(usize, &Message) -> bool) {
        for i in (0..self.messages.len()).rev() {
            if gone(i, &self.messages[i]) {
                self.messages.remove(i);
                self.list.splice(i..i + 1, 0);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    pub fn row(&self, index: usize) -> impl IntoElement + use<> {
        let row = div().w_full().px_3().py_1().text_sm().line_height(px(19.)).text_color(rgb(TEXT));
        let Some(message) = self.messages.get(index) else { return row };
        let mut color = Hsla::from(rgb(message.color.unwrap_or(GOLD)));
        color.l = color.l.max(0.6); // viewers pick colors for a white page too
        let name = HighlightStyle { color: Some(color), font_weight: Some(FontWeight::BOLD), ..Default::default() };
        let written = |text: String| StyledText::new(text).with_highlights([(0..message.name.len(), name)]);
        if message.words.is_empty() {
            return row.child(written(format!("{}: {}", message.name, message.text)));
        }
        let words = message.words.iter().enumerate().map(|(i, (word, emote))| {
            let word_box = div().max_w_full();
            let Some((url, picture)) = emote.as_ref().and_then(|url| Some((url, self.pictures.get(url)?.as_ref()?))) else {
                return word_box.child(word.clone());
            };
            let size = picture.size(0);
            let width = EMOTE_HEIGHT * size.width.0 as f32 / size.height.0 as f32;
            // GPUI remembers the animation frame by ID, so the ID must change together with the picture
            let id = ElementId::Name(SharedString::from(format!("{}-{i}-{url}", message.id)));
            word_box.child(img(picture.clone()).id(id).h(px(EMOTE_HEIGHT)).w(px(width.min(112.))).object_fit(ObjectFit::Contain))
        });
        row.flex().flex_wrap().items_center().gap_x_1().child(div().max_w_full().child(written(format!("{}:", message.name)))).children(words)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = "@badge-info=;color=#0000FF;display-name=Jan_RP;id=a1;mod=0 :jan_rp!jan_rp@jan_rp.tmi.twitch.tv PRIVMSG #kowal :hej :) co tam";

    #[test]
    fn reads_messages_and_moderation() {
        let Some(Event::Message(message)) = parse(LINE) else { panic!("message") };
        assert_eq!((message.name.as_str(), message.color, message.text.as_str()), ("Jan_RP", Some(0xff), "hej :) co tam"));
        let plain = "@color=;display-name=;id=b2 :ewa!ewa@ewa.tmi.twitch.tv PRIVMSG #kowal :\u{1}ACTION macha\u{1}";
        let Some(Event::Message(message)) = parse(plain) else { panic!("action") };
        assert_eq!((message.name.as_str(), message.color, message.text.as_str()), ("ewa", None, "macha"));
        assert_eq!(parse("@login=ewa;target-msg-id=b2 :tmi.twitch.tv CLEARMSG #kowal :macha"), Some(Event::Delete("b2".into())));
        assert_eq!(parse("@room-id=1 :tmi.twitch.tv CLEARCHAT #kowal :ewa"), Some(Event::Clear(Some("ewa".into()))));
        assert_eq!(parse("@room-id=1 :tmi.twitch.tv CLEARCHAT #kowal"), Some(Event::Clear(None)));
        assert_eq!(parse(":tmi.twitch.tv 001 justinfan1 :Welcome, GLHF!"), None);
        assert_eq!(parse("@slow=0 :tmi.twitch.tv ROOMSTATE #kowal"), None);
        assert_eq!(parse("@room-id=../1 :tmi.twitch.tv ROOMSTATE #kowal"), None);
        assert_eq!(parse("@room-id=12;slow=0 :tmi.twitch.tv ROOMSTATE #kowal"), Some(Event::Room("12".into())));
    }

    #[test]
    fn finds_emotes_in_messages() {
        let (wanted, addresses) = mpsc::channel();
        let mut chat = Chat::new(wanted);
        // positions count characters, not bytes
        let line = LINE.replace(";id=a1", ";emotes=25:5-9,17-21/zly!:0-3;id=a1").replace("hej :) co tam", "żółć Kappa  KEKW Kappa");
        chat.apply(parse(&line).unwrap());
        let kappa = emotes::twitch("25").unwrap();
        let found = |chat: &Chat| chat.messages[0].words.iter().map(|(w, e)| (w.clone(), e.clone())).collect::<Vec<_>>();
        let word = |w: &str, e: Option<&str>| (w.to_string(), e.map(str::to_string));
        assert_eq!(found(&chat), [word("żółć", None), word("Kappa", Some(&kappa)), word("KEKW", None), word("Kappa", Some(&kappa))]);
        chat.apply(Event::Names(Names::from([("KEKW".into(), "https://k".into())])));
        assert_eq!(found(&chat)[2], word("KEKW", Some("https://k")));
        assert_eq!(addresses.try_iter().collect::<Vec<_>>(), [kappa, "https://k".to_string()]);
        chat.apply(parse(LINE).unwrap());
        assert!(chat.messages[1].words.is_empty());
    }

    #[test]
    fn removed_and_old_messages_leave_the_list() {
        let mut chat = Chat::new(mpsc::channel().0);
        for i in 0..KEPT + 2 {
            chat.apply(parse(&LINE.replace("id=a1", &format!("id=m{i}"))).unwrap());
        }
        assert_eq!((chat.messages.len(), chat.messages[0].id.as_str()), (KEPT, "m2"));
        chat.apply(Event::Delete("m5".into()));
        assert_eq!((chat.messages.len(), chat.list.item_count()), (KEPT - 1, KEPT - 1));
        chat.apply(Event::Clear(Some("inny".into())));
        assert_eq!(chat.messages.len(), KEPT - 1);
        chat.apply(Event::Clear(Some("jan_rp".into())));
        assert_eq!((chat.messages.len(), chat.list.item_count()), (0, 0));
    }
}
