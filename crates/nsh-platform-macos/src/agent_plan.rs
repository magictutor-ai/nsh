// MagicTutor fork: 在脱离 dev server 的独立/隔离包中直接按本地 JSON 测试计划或常驻 Worker Socket 驱动原生回放；退场条件：上游内置无 dev server 本地原生回放计划执行器后可移除。
use std::rc::Rc;

use dispatch2::DispatchQueue;
use nsh_dev::protocol::{StepOutcome, TestStep};
use nsh_testing::agent::{Agent, Model};
use objc2_app_kit::NSApplication;

use crate::{agent::MacNative, surface::Surface};

/// Observes this surface before its first mount and runs the existing native
/// test driver off the main queue. Unlike a dev-server test, it does not set
/// up a replacement app, storage, clock, clipboard or environment.
pub(crate) fn start_plan(surface: &Rc<Surface>, path: &std::path::Path) {
    let path = path.to_path_buf();
    let model = std::sync::Arc::new(Model::default());
    surface.set_test_model(Some(model.clone()), true);
    let key = surface.key();
    let native = MacNative::new(key);
    std::thread::spawn(move || {
        let result_path = path.with_extension("result.json");
        let result = (|| -> Result<serde_json::Value, String> {
            let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
            let steps: Vec<TestStep> =
                serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
            let agent = Agent::new(model, Box::new(native));
            let mut results = Vec::new();
            let mut passed = true;
            for (index, step) in steps.into_iter().enumerate() {
                let outcome = agent.take(step.clone());
                let failed = matches!(outcome, StepOutcome::Failed { .. });
                results.push(serde_json::json!({
                    "index": index,
                    "step": step,
                    "result": outcome,
                }));
                if failed {
                    passed = false;
                    let _ = agent.take(TestStep::Drop);
                    break;
                }
            }
            let _ = agent.take(TestStep::Drop);
            Ok(serde_json::json!({ "passed": passed, "results": results }))
        })()
        .unwrap_or_else(|error| serde_json::json!({ "passed": false, "error": error }));
        DispatchQueue::main().exec_sync(move || {
            if let Some(surface) = Surface::with_key(key) {
                surface.set_test_model(None, false);
            }
        });
        match serde_json::to_vec_pretty(&result)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                std::fs::write(&result_path, bytes).map_err(|error| error.to_string())
            }) {
            Ok(()) => {
                log::info!(target: "nsh::test", "native plan finished: {}", result_path.display())
            }
            Err(error) => log::error!(target: "nsh::test", "native plan report failed: {error}"),
        }
    });
}

/// Starts a persistent Unix-socket worker that runs consecutive native test
/// plans without relaunching the app process.
pub(crate) fn start_worker(
    surface: &Rc<Surface>,
    socket_path: &std::path::Path,
    reset_hook: Option<crate::app::NativeTestHook>,
) {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let socket_path = socket_path.to_path_buf();
    let model = std::sync::Arc::new(Model::default());
    surface.set_test_model(Some(model.clone()), true);
    let key = surface.key();

    std::thread::spawn(move || {
        if let Some(parent) = socket_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::remove_file(&socket_path);
        let listener = match UnixListener::bind(&socket_path) {
            Ok(l) => l,
            Err(error) => {
                log::error!(
                    target: "nsh::test",
                    "native worker failed to bind {}: {error}",
                    socket_path.display()
                );
                return;
            }
        };
        log::info!(target: "nsh::test", "native worker listening: {}", socket_path.display());

        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            let mut reader = BufReader::new(match stream.try_clone() {
                Ok(cloned) => cloned,
                Err(_) => continue,
            });
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                continue;
            }
            let req: serde_json::Value = match serde_json::from_str(line.trim()) {
                Ok(v) => v,
                Err(error) => {
                    let _ = writeln!(
                        stream,
                        "{}",
                        serde_json::json!({ "ok": false, "error": format!("invalid json: {error}") })
                    );
                    continue;
                }
            };
            match req.get("action").and_then(|v| v.as_str()) {
                Some("ping") => {
                    let _ = writeln!(stream, "{}", serde_json::json!({ "ok": true }));
                }
                Some("shutdown") => {
                    let _ = writeln!(stream, "{}", serde_json::json!({ "ok": true }));
                    let _ = stream.flush();
                    DispatchQueue::main().exec_sync(move || {
                        if let Some(surface) = Surface::with_key(key) {
                            surface.set_test_model(None, false);
                            let app = NSApplication::sharedApplication(surface.mtm);
                            app.terminate(None);
                        }
                    });
                    break;
                }
                Some("run_plan") => {
                    let plan_path = req
                        .get("plan_path")
                        .and_then(|v| v.as_str())
                        .map(std::path::PathBuf::from);
                    let result_path = req
                        .get("result_path")
                        .and_then(|v| v.as_str())
                        .map(std::path::PathBuf::from);
                    let (Some(plan_path), Some(result_path)) = (plan_path, result_path) else {
                        let _ = writeln!(
                            stream,
                            "{}",
                            serde_json::json!({ "ok": false, "error": "missing plan_path or result_path" })
                        );
                        continue;
                    };
                    DispatchQueue::main().exec_sync(move || {
                        crate::synth::clear_background_press();
                        if let Some(surface) = Surface::with_key(key) {
                            if let Some(board) = crate::system::test_pasteboard(&surface) {
                                board.clearContents();
                            }
                        }
                    });
                    let mut workspace_meta = serde_json::Value::Null;
                    if let Some(reset) = req.get("reset")
                        && !reset.is_null()
                    {
                        if let Some(hook) = &reset_hook {
                            let mut payload = reset.clone();
                            if let Some(obj) = payload.as_object_mut() {
                                obj.insert(
                                    "action".to_owned(),
                                    serde_json::Value::String("reset_workspace".to_owned()),
                                );
                            }
                            match (hook.0)(payload) {
                                Ok(meta) => workspace_meta = meta,
                                Err(error) => {
                                    let _ = writeln!(
                                        stream,
                                        "{}",
                                        serde_json::json!({ "ok": false, "error": error })
                                    );
                                    continue;
                                }
                            }
                        }
                    }

                    let mut passed = false;
                    let result = (|| -> Result<serde_json::Value, String> {
                        let bytes = std::fs::read(&plan_path).map_err(|error| error.to_string())?;
                        let steps: Vec<TestStep> =
                            serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
                        let native = MacNative::new(key);
                        let agent = Agent::new(model.clone(), Box::new(native));
                        let mut results = Vec::new();
                        let mut all_passed = true;
                        for (index, step) in steps.into_iter().enumerate() {
                            let outcome = agent.take(step.clone());
                            let failed = matches!(outcome, StepOutcome::Failed { .. });
                            results.push(serde_json::json!({
                                "index": index,
                                "step": step,
                                "result": outcome,
                            }));
                            if failed {
                                all_passed = false;
                                let _ = agent.take(TestStep::Drop);
                                break;
                            }
                        }
                        let _ = agent.take(TestStep::Drop);
                        passed = all_passed;
                        Ok(serde_json::json!({ "passed": all_passed, "results": results }))
                    })()
                    .unwrap_or_else(|error| {
                        passed = false;
                        serde_json::json!({ "passed": false, "error": error })
                    });

                    if let Some(hook) = &reset_hook {
                        let _ = (hook.0)(serde_json::json!({ "action": "flush_active" }));
                    }

                    let tmp_result = result_path.with_extension("result.json.tmp");
                    let write_res = serde_json::to_vec_pretty(&result)
                        .map_err(|error| error.to_string())
                        .and_then(|bytes| {
                            std::fs::write(&tmp_result, bytes).map_err(|error| error.to_string())
                        })
                        .and_then(|()| {
                            std::fs::rename(&tmp_result, &result_path)
                                .map_err(|error| error.to_string())
                        });
                    match write_res {
                        Ok(()) => {
                            let _ = writeln!(
                                stream,
                                "{}",
                                serde_json::json!({
                                    "ok": true,
                                    "passed": passed,
                                    "workspace": workspace_meta,
                                })
                            );
                        }
                        Err(error) => {
                            let _ = writeln!(
                                stream,
                                "{}",
                                serde_json::json!({ "ok": false, "error": error })
                            );
                        }
                    }
                }
                other => {
                    let _ = writeln!(
                        stream,
                        "{}",
                        serde_json::json!({
                            "ok": false,
                            "error": format!("unknown worker action: {other:?}")
                        })
                    );
                }
            }
            let _ = stream.flush();
        }
        let _ = std::fs::remove_file(&socket_path);
    });
}
