//! `TextView`: a document of Markdown, HTML or the app's own blocks,
//! shown with the primitives (texts, views, images), styled by the app
//! part by part.

mod common;
pub mod document;
mod extension;
mod formula;
pub(crate) mod highlight;
mod html;
mod markdown;
#[cfg(feature = "math")]
mod math;
mod parts;
// MagicTutor fork: 流式逐字/块级 60fps 淡入动画状态机与多行 LaTeX 容错补齐；退场条件：上游 TextView 原生支持流式逐字淡入动效。
mod reveal;
mod search;
mod selection;
mod tex_text;
mod view;

/// Makes formulas typeset in a web runtime: the gate of its side module
/// (`nsh_feature_math`), which holds what this reaches and nothing else does.
#[cfg(all(feature = "math", target_arch = "wasm32"))]
#[doc(hidden)]
pub use self::formula::install as install_math;
// MagicTutor fork: 导出底层数学公式渲染入口 render_math_formula，供宿主与 tutorlang-reader 复用 KaTeX 渲染器；退场条件：上游公开公式渲染 API。
/// Typesets and renders a TeX math formula as an element using the built-in
/// KaTeX renderer (`None` when the TeX cannot be parsed).
#[cfg(feature = "math")]
pub fn render_math_formula(
    tex: &str,
    display: bool,
    size: f32,
) -> Option<nsh_core::prelude::AnyElement> {
    self::math::formula(tex, display, size)
}
pub(crate) use self::parts::{merge_styles, state_part_style};
pub use self::{
    document::{
        Alert, Block, CodeBlock, ColumnAlign, CustomNode, Document, Footnote, Image, ImageLength,
        Inline, ListItem, Table, TableCell,
    },
    extension::{
        ConversionId, MarkdownExtension, MarkdownOptions, MarkdownPlugin, MarkdownPlugins,
        ParseContext, Parser, mdast,
    },
    markdown::MarkdownStream,
    parts::{PartStyle, TextViewClasses, TextViewPart, TextViewParts, TextViewStyles},
    search::TextViewRange,
    selection::{TextSelectionFormat, TextSelectionOptions},
    view::{
        CodeHighlighter, TextView, TextViewApi, TextViewCodeAction, TextViewCodeActionEvent,
        TextViewContextMenuSelectEvent, TextViewElement, TextViewEvent, TextViewImageContext,
        TextViewImageLink, TextViewLinkPressEvent, TextViewLinks, TextViewMath, TextViewMenuItem,
        TextViewProps, TextViewSelectionEvent, TextViewTaskPressEvent, text_view,
    },
};
