//! A clipboard of the embedder's own: when the core has one
//! ([`crate::Core::set_clipboard`]), the app's clipboard calls (`nsh/base`'s
//! `Clipboard`, `setString`, `getString`, `hasString`) are served from it
//! rather than the system's, so that a test's clipboard is its own and the
//! machine's stays as it was (`nsh test --target`). Text inputs' own copy
//! and paste stay the system's.

use std::{collections::BTreeMap, sync::Mutex};

use crate::element::ClipboardItem as ElementClipboardItem;

// MagicTutor fork: 支持多格式剪贴板（富文本 HTML 与自定义二进制格式 UTI）单次原子读写，全四端一等支持；退场条件：上游 ClipboardBackend 原生支持自定义二进制格式后可移除。
/// UTF-8 HTML that platforms expose under their native HTML format.
pub const HTML_FORMAT: &str = "text/html";

/// One clipboard item, with a readable fallback and named binary representations.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClipboardItem {
    /// Plain UTF-8 text, independent of custom representations.
    pub text: Option<String>,
    /// Platform format names and their raw bytes.
    pub data: BTreeMap<String, Vec<u8>>,
}

impl ClipboardItem {
    /// Only the requested custom formats; always preserves the text fallback.
    pub fn requested(mut self, formats: &[String]) -> Self {
        self.data.retain(|key, _| formats.contains(key));
        self
    }

    /// Converts a portable text/HTML item for a platform without custom formats.
    pub fn text_and_html(&self) -> Result<ElementClipboardItem, String> {
        if self.data.keys().any(|format| format != HTML_FORMAT) {
            return Err("custom clipboard format is unsupported on this platform".into());
        }
        let text = self.text.clone().ok_or("clipboard item needs plain text")?;
        let html = self
            .data
            .get(HTML_FORMAT)
            .map(|bytes| {
                String::from_utf8(bytes.clone())
                    .map_err(|_| "clipboard HTML is not UTF-8".to_owned())
            })
            .transpose()?;
        Ok(ElementClipboardItem { text, html })
    }
}

/// An acknowledgement of a multi-format read or write.
pub fn item_answer(id: u32, result: Result<Option<ClipboardItem>, String>) -> crate::EventPayload {
    crate::EventPayload::Map(vec![
        ("id", crate::PayloadValue::Number(f64::from(id))),
        (
            "itemResult",
            crate::PayloadValue::Str(
                serde_json::to_string(&result).expect("clipboard result JSON"),
            ),
        ),
    ])
}

/// What the app's clipboard calls keep.
pub trait ClipboardBackend: Send + Sync {
    /// The text it holds.
    fn text(&self) -> Option<String>;
    /// Holds `text` from now on, alone (`None`: nothing).
    fn set_text(&self, text: Option<String>);
    /// The item it holds (`Clipboard.write`), every format it keeps; a
    /// backend that keeps text only holds an item of its text.
    fn item(&self) -> Option<ElementClipboardItem> {
        self.text()
            .map(|text| ElementClipboardItem { text, html: None })
    }
    /// Holds `item` from now on (`None`: nothing, as after an image was
    /// copied, which the backend does not keep). A backend that keeps text
    /// only keeps the item's text.
    fn set_item(&self, item: Option<ElementClipboardItem>) {
        self.set_text(item.map(|item| item.text));
    }
    /// Reads an item with custom formats without coercing its custom data to text.
    fn read_item_formats(&self, _formats: &[String]) -> Result<Option<ClipboardItem>, String> {
        Err("multi-format clipboard is unsupported by this backend".into())
    }
    /// Writes one multi-format item in a single operation.
    fn write_item_formats(&self, _item: ClipboardItem) -> Result<(), String> {
        Err("multi-format clipboard is unsupported by this backend".into())
    }
}

#[derive(Debug, Default)]
struct MemorySlot {
    item: Option<ClipboardItem>,
}

/// A clipboard in memory.
#[derive(Debug, Default)]
pub struct MemoryClipboard {
    slot: Mutex<MemorySlot>,
}

impl MemoryClipboard {
    /// A clipboard holding `text` at first.
    pub fn new(text: Option<String>) -> MemoryClipboard {
        MemoryClipboard {
            slot: Mutex::new(MemorySlot {
                item: text.map(|text| ClipboardItem {
                    text: Some(text),
                    data: BTreeMap::new(),
                }),
            }),
        }
    }
}

impl ClipboardBackend for MemoryClipboard {
    fn text(&self) -> Option<String> {
        self.slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .item
            .as_ref()
            .and_then(|item| item.text.clone())
    }

    fn set_text(&self, text: Option<String>) {
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).item = text.map(|text| ClipboardItem {
            text: Some(text),
            data: BTreeMap::new(),
        });
    }

    fn item(&self) -> Option<ElementClipboardItem> {
        let slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        let item = slot.item.as_ref()?;
        let text = item.text.clone()?;
        let html = item
            .data
            .get(HTML_FORMAT)
            .and_then(|bytes| String::from_utf8(bytes.clone()).ok());
        Some(ElementClipboardItem { text, html })
    }

    fn set_item(&self, item: Option<ElementClipboardItem>) {
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).item = item.map(|item| {
            let mut data = BTreeMap::new();
            if let Some(html) = item.html {
                data.insert(HTML_FORMAT.to_owned(), html.into_bytes());
            }
            ClipboardItem {
                text: Some(item.text),
                data,
            }
        });
    }

    fn read_item_formats(&self, formats: &[String]) -> Result<Option<ClipboardItem>, String> {
        Ok(self
            .slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .item
            .clone()
            .map(|item| item.requested(formats)))
    }

    fn write_item_formats(&self, item: ClipboardItem) -> Result<(), String> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).item = Some(item);
        Ok(())
    }
}
