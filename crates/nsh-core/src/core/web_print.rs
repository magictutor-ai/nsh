//! Owns private print staging and settles each request once.
// MagicTutor fork: 管理 WebView 分页打印 PDF 临时暂存目录、超时与硬链接发布（macOS 桌面专属，其他端显式返回 ERR_UNSUPPORTED）；退场条件：上游 WebView 原生提供 PDF 导出后可移除。

use std::{
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use super::{Core, Kind};
use crate::{
    Command, JsonValue, NodeId,
    element::{
        Task,
        task::{self, Action, AnswerSlot},
    },
    webview::{PrintOptions, WebViewOperation, WebViewRequest},
};

pub(super) struct Pending {
    node: NodeId,
    staging: tempfile::TempDir,
    destination: PathBuf,
    answer: AnswerSlot<Result<u64, String>>,
    _deadline: Task<()>,
}

impl<M: crate::TextEngine> Core<M> {
    pub(super) fn start_web_print(
        &mut self,
        node: NodeId,
        destination: PathBuf,
        options: PrintOptions,
        answer: AnswerSlot<Result<u64, String>>,
    ) {
        if Rc::strong_count(&answer) == 1 {
            return;
        }
        let (node, staging) = match self.web_print_target(node, &destination, options) {
            Ok(target) => target,
            Err(error) => {
                answer.borrow_mut().deliver(Err(error));
                return;
            }
        };
        #[cfg(all(target_arch = "wasm32", feature = "webview-no-downloads"))]
        {
            let _ = (node, staging, destination, options);
            answer.borrow_mut().deliver(Err("ERR_UNSUPPORTED".into()));
            return;
        }
        #[cfg(not(all(target_arch = "wasm32", feature = "webview-no-downloads")))]
        {
            let id = self.alloc_webview_request();
            let operation = WebViewOperation::PrintToPdf {
                staging: staging.path().join("print.pdf"),
                options,
            };
            let deadline = task::act_after(
                &self.components.executor,
                crate::ROOT_ID,
                Duration::from_secs(30),
                Action::WebPrintTimeout(id),
            );
            self.components.web_prints.insert(
                id,
                Pending {
                    node,
                    staging,
                    destination,
                    answer,
                    _deadline: deadline,
                },
            );
            self.commands.push((
                node,
                Command::WebViewRequest(WebViewRequest { id, operation }),
            ));
        }
    }

    fn web_print_target(
        &self,
        node: NodeId,
        destination: &Path,
        options: PrintOptions,
    ) -> Result<(NodeId, tempfile::TempDir), String> {
        if !self.components.environment.webview_requests
            || self.components.environment.os != crate::platform::Os::MacOs
        {
            return Err("ERR_UNSUPPORTED".into());
        }
        let node = self.native_id(node);
        if !self
            .key(node)
            .ok()
            .is_some_and(|key| self.nodes[key as usize].kind == Kind::WebView)
        {
            return Err("ERR_WEBVIEW_ABORTED".into());
        }
        if !self.access.allows_webviews() {
            return Err("ERR_ACCESS_DENIED".into());
        }
        if !destination.is_absolute() || destination.file_name().is_none() || !options.valid() {
            return Err("ERR_INVALID_ARGUMENT".into());
        }
        if self
            .components
            .web_prints
            .values()
            .any(|pending| pending.node == node)
        {
            return Err("ERR_WEBVIEW_PRINT_BUSY".into());
        }
        let parent = destination.parent().ok_or("ERR_INVALID_ARGUMENT")?;
        let staging = tempfile::Builder::new()
            .prefix(".web-print-")
            .tempdir_in(parent)
            .map_err(|error| format!("ERR_WEBVIEW_PRINT: {error}"))?;
        Ok((node, staging))
    }

    pub(super) fn answer_web_print(&mut self, node: NodeId, id: u64, reply: &JsonValue) -> bool {
        let Some(pending) = self.components.web_prints.get(&id) else {
            return false;
        };
        if pending.node != node {
            return true;
        }
        let pending = self
            .components
            .web_prints
            .remove(&id)
            .expect("checked request");
        if Rc::strong_count(&pending.answer) > 1 {
            let result = pending.publish(reply);
            pending.answer.borrow_mut().deliver(result);
        }
        true
    }

    pub(super) fn timeout_web_print(&mut self, id: u64) {
        if let Some(pending) = self.components.web_prints.remove(&id) {
            pending
                .answer
                .borrow_mut()
                .deliver(Err("ERR_TIMED_OUT".into()));
        }
    }

    pub(super) fn cancel_web_prints(&mut self, node: NodeId) {
        self.components.web_prints.retain(|_, pending| {
            if pending.node != node {
                return true;
            }
            pending
                .answer
                .borrow_mut()
                .deliver(Err("ERR_WEBVIEW_ABORTED".into()));
            false
        });
    }
}

impl Pending {
    fn publish(&self, reply: &JsonValue) -> Result<u64, String> {
        if reply.get("ok").and_then(JsonValue::as_bool) != Some(true) {
            return Err(reply
                .get("error")
                .and_then(JsonValue::as_str)
                .unwrap_or("ERR_WEBVIEW_PRINT")
                .to_owned());
        }
        let bytes = reply
            .pointer("/value/bytes")
            .and_then(JsonValue::as_u64)
            .filter(|bytes| *bytes > 0)
            .ok_or("ERR_WEBVIEW_PRINT")?;
        let staged = self.staging.path().join("print.pdf");
        std::fs::hard_link(staged, &self.destination)
            .map_err(|error| format!("ERR_WEBVIEW_PRINT: {error}"))?;
        Ok(bytes)
    }
}
