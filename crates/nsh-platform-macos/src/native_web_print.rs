//! AppKit paginates the live WKWebView and saves inside core-owned staging.
// MagicTutor fork: 使用 AppKit NSPrintOperation 将实时 WKWebView 分页导出为 PDF，用于网页资料转 PDF 导入；退场条件：上游 macOS 后端原生支持 WebView PrintToPdf 后可移除。

use std::{ffi::c_void, path::Path};

use nsh_core::webview::PrintOptions;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, Weak},
    runtime::{AnyObject, Bool, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSPrintInfo, NSPrintJobSavingURL, NSPrintOperation, NSPrintSaveJob, NSPrintingPaginationMode,
};
use objc2_foundation::{NSNumber, NSObject, NSObjectProtocol, NSSize, NSString, NSURL};

use super::{WebHandler, as_view};

type Completion = Box<dyn FnOnce(Result<u64, String>)>;

struct Job {
    web: Weak<WebHandler>,
    generation: u64,
    staging: std::path::PathBuf,
    complete: std::cell::RefCell<Option<Completion>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Job]
    #[name = "NshWebPrintObserver"]
    struct PrintObserver;

    unsafe impl NSObjectProtocol for PrintObserver {}

    impl PrintObserver {
        #[unsafe(method(printOperationDidRun:success:contextInfo:))]
        fn finished(&self, _operation: &NSPrintOperation, success: Bool, context: *mut c_void) {
            // SAFETY: runOperationModal was handed an owning reference for this
            // one completion, so the delegate stays alive after an unmount.
            let _delegate = unsafe { Retained::from_raw(context.cast::<Self>()) };
            let job = self.ivars();
            let current = job.web.load().is_some_and(|handler| {
                let ivars = handler.ivars();
                ivars.printing.set(false);
                ivars.print_generation.get() == job.generation
            });
            let result = if !current {
                Err("ERR_WEBVIEW_ABORTED".into())
            } else if !success.as_bool() {
                Err("ERR_WEBVIEW_PRINT".into())
            } else {
                std::fs::metadata(&job.staging)
                    .map(|metadata| metadata.len())
                    .map_err(|error| format!("ERR_WEBVIEW_PRINT: {error}"))
            };
            if let Some(complete) = job.complete.borrow_mut().take() {
                complete(result);
            }
        }
    }
);

pub(super) fn is_main_frame_pdf(response: &AnyObject) -> bool {
    // SAFETY: the navigation delegate supplies a WKNavigationResponse.
    unsafe {
        let main: Bool = msg_send![response, isForMainFrame];
        if !main.as_bool() {
            return false;
        }
        let resource: Retained<AnyObject> = msg_send![response, response];
        let mime: Option<Retained<NSString>> = msg_send![&resource, MIMEType];
        mime.is_some_and(|mime| mime.to_string().eq_ignore_ascii_case("application/pdf"))
    }
}

pub(super) fn start(
    web: &AnyObject,
    handler: &WebHandler,
    staging: &Path,
    options: PrintOptions,
    complete: impl FnOnce(Result<u64, String>) + 'static,
) -> Result<(), &'static str> {
    let ivars = handler.ivars();
    if !ivars.can_print.get() {
        return Err("ERR_WEBVIEW_NOT_READY");
    }
    if ivars.printing.get() {
        return Err("ERR_WEBVIEW_PRINT_BUSY");
    }
    let Some(path) = staging.to_str() else {
        return Err("ERR_INVALID_ARGUMENT");
    };
    // SAFETY: the caller supplies the mounted WKWebView, an NSView subclass.
    let window = unsafe { as_view(web) }
        .window()
        .ok_or("ERR_WEBVIEW_ABORTED")?;
    let info = NSPrintInfo::new();
    info.setPaperSize(NSSize::new(options.paper_width_pt, options.paper_height_pt));
    info.setLeftMargin(options.margin_pt);
    info.setRightMargin(options.margin_pt);
    info.setTopMargin(options.margin_pt);
    info.setBottomMargin(options.margin_pt);
    info.setHorizontalPagination(NSPrintingPaginationMode::Fit);
    info.setVerticalPagination(NSPrintingPaginationMode::Automatic);
    info.setHorizontallyCentered(false);
    info.setVerticallyCentered(false);
    let output = NSURL::fileURLWithPath(&NSString::from_str(path));
    // SAFETY: these are NSPrintInfo's AppKit job keys and values, set before printing.
    let operation: Retained<NSPrintOperation> = unsafe {
        info.setJobDisposition(NSPrintSaveJob);
        let dictionary = info.dictionary();
        dictionary.setObject_forKey(
            output.as_ref(),
            ProtocolObject::from_ref(NSPrintJobSavingURL),
        );
        dictionary.setObject_forKey(
            NSNumber::numberWithBool(options.print_backgrounds).as_ref(),
            ProtocolObject::from_ref(&*NSString::from_str("NSPrintBackgrounds")),
        );
        msg_send![web, printOperationWithPrintInfo: &*info]
    };
    operation.setShowsPrintPanel(false);
    operation.setShowsProgressPanel(false);
    let mtm = MainThreadMarker::from(handler);
    let delegate = PrintObserver::alloc(mtm).set_ivars(Job {
        web: Weak::new(handler),
        generation: ivars.print_generation.get(),
        staging: staging.to_owned(),
        complete: std::cell::RefCell::new(Some(Box::new(complete))),
    });
    // SAFETY: NSObject's designated initializer.
    let delegate: Retained<PrintObserver> = unsafe { msg_send![super(delegate), init] };
    let context = Retained::into_raw(delegate.clone()).cast::<c_void>();
    ivars.printing.set(true);
    // SAFETY: the delegate implements this selector and the retained context
    // is released only by that callback. The window is alive for this call.
    unsafe {
        operation.runOperationModalForWindow_delegate_didRunSelector_contextInfo(
            &window,
            Some(&delegate),
            Some(sel!(printOperationDidRun:success:contextInfo:)),
            context,
        );
    }
    Ok(())
}
