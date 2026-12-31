//! What one load of a page showed: what `probe.js` measured in it, and what Chrome said about its network traffic.

use crate::loadlog::{Certificate, Mixed, Request, ScriptError};
use serde::Deserialize;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Desktop,
    Phone,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Element {
    /// Finds the element again, also in another load of the page. More than one part means shadow roots.
    pub path: Vec<String>,
    pub tag: String,
    /// The opening tag.
    pub open: String,
    pub html: String,
    pub text: String,
    /// "menu", "page header", "footer", "form", "pop-up" or nothing.
    pub place: String,
    /// What its own code suggests it is for.
    pub clue: String,
    pub href: String,
    pub kind: String,
    pub placeholder: String,
    pub field: String,
    pub shown: bool,
    pub disabled: bool,
    pub hidden: bool,
    pub has_alt: bool,
    pub in_control: bool,
    pub rect: Rect,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Control {
    pub rect: Rect,
    /// 0 for the page itself; each part that stays in place while the page scrolls has a number of its own.
    #[serde(default)]
    pub layer: usize,
    pub exempt: bool,
    /// Given only for the ones that are small.
    pub about: Option<Element>,
}

/// Red, green, blue (0 to 255) and opacity (0 to 1).
pub type Colour = [f64; 4];

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TextStyle {
    pub ink: Colour,
    /// Backgrounds from the text outwards, up to the first solid one.
    pub layers: Vec<Colour>,
    pub px: f64,
    pub bold: bool,
    pub count: usize,
    pub samples: Vec<Element>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Wide {
    pub screen: f64,
    pub page: f64,
    pub culprits: Vec<Element>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Picture {
    pub src: String,
    pub broken: bool,
    pub natural_width: f64,
    pub natural_height: f64,
    pub no_alt: bool,
    pub about: Option<Element>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Suspect {
    pub text: String,
    pub about: Element,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PageLink {
    pub url: String,
    pub text: String,
    pub menu: bool,
    pub shown: bool,
    pub download: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Speed {
    /// When the largest thing on the first screen was there, in milliseconds.
    pub lcp: f64,
    pub first_byte: f64,
    /// Time the page's scripts kept the browser busy before that.
    pub busy: f64,
    pub lcp_url: String,
    pub lcp_file_start: f64,
    pub lcp_file_end: f64,
    pub lcp_element: Option<Element>,
    pub shift: f64,
    pub moved: Option<Element>,
    pub blocking: Vec<String>,
}

/// A box on the page that asks a visitor for a password or an email address.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct FormField {
    /// "password" or "email".
    pub kind: String,
    /// The form's `method` as written, in small letters; empty when it is not written.
    pub method: String,
    /// Where the form is sent, when the form says so.
    pub action: String,
    pub about: Element,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Page {
    pub url: String,
    pub title: String,
    pub description: Option<String>,
    pub robots: String,
    pub viewport: Option<String>,
    pub csp: bool,
    pub canonical: String,
    pub lang: String,
    pub html_tag: String,
    pub h1: String,
    pub text: String,
    pub code: usize,
    pub seen: usize,
    pub wide: Wide,
    pub controls: Vec<Control>,
    pub styles: Vec<TextStyle>,
    pub pictures: Vec<Picture>,
    pub suspects: Vec<Suspect>,
    pub links: Vec<PageLink>,
    pub forms: Vec<FormField>,
}

/// Text whose contrast was computed and then checked against the pixels on the screen.
#[derive(Debug, Clone)]
pub struct PaleText {
    pub about: Element,
    pub ink: [u8; 3],
    pub ground: [u8; 3],
    pub ratio: f64,
    pub needed: f64,
    pub px: f64,
    pub bold: bool,
}

/// A key found in a file the site serves. The value itself is not kept anywhere.
#[derive(Debug, Clone)]
pub struct FoundKey {
    pub hit: crate::text::KeyHit,
    pub file: String,
}

/// A form field, button or link for which Chrome computed no name.
#[derive(Debug, Clone)]
pub struct Nameless {
    pub role: String,
    pub about: Element,
}

#[derive(Debug, Clone)]
pub struct Load {
    pub url: Url,
    pub screen: Screen,
    pub status: u16,
    pub headers: std::collections::HashMap<String, String>,
    pub page: Page,
    pub speed: Speed,
    pub nameless: Vec<Nameless>,
    pub pale: Vec<PaleText>,
    pub keys: Vec<FoundKey>,
    pub requests: Vec<Request>,
    pub errors: Vec<ScriptError>,
    pub mixed: Vec<Mixed>,
    pub certificate: Option<Certificate>,
}
