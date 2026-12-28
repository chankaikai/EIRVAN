//! 插件 WASM 沙箱运行时（手册 20.3）：无 WASI，插件默认无文件/网络访问；
//! 每次调用限燃料（执行时间代理）与内存，超限终止不影响主程序。
use std::path::Path;
use wasmtime::*;

pub struct RunResult {
    pub code: i32,
    pub logs: Vec<String>,
    /// 插件通过 env.doc_append 追加到当前文档的文本（需 documents.write）
    pub appended: String,
}

struct Host {
    logs: Vec<String>,
    limiter: StoreLimits,
    document: Option<String>,
    allow_write: bool,
    appended: String,
}

/// 在沙箱里执行插件的一个导出函数（无参，返回 i32 状态码）。
/// 宿主只提供 env.host_log(ptr, len) 把插件内存里的 UTF-8 文本记入日志。
pub fn run_plugin_command(
    wasm_path: &Path,
    export: &str,
    document: Option<&str>,
    allow_write: bool,
) -> Result<RunResult, String> {
    let bytes = std::fs::read(wasm_path).map_err(|e| format!("读取插件失败：{e}"))?;
    let mut config = Config::new();
    config.consume_fuel(true);
    let engine = Engine::new(&config).map_err(|e| e.to_string())?;
    let module = Module::new(&engine, &bytes).map_err(|e| format!("插件模块无效：{e}"))?;
    let limits = StoreLimitsBuilder::new()
        .memory_size(16 * 1024 * 1024)
        .instances(1)
        .build();
    let mut store = Store::new(
        &engine,
        Host {
            logs: Vec::new(),
            limiter: limits,
            document: document.map(str::to_owned),
            allow_write,
            appended: String::new(),
        },
    );
    store.limiter(|h| &mut h.limiter);
    store.set_fuel(50_000_000).map_err(|e| e.to_string())?;
    let mut linker = Linker::new(&engine);
    linker
        .func_wrap(
            "env",
            "host_log",
            |mut caller: Caller<'_, Host>, ptr: i32, len: i32| {
                if let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) {
                    let data = mem.data(&caller);
                    let (p, l) = (ptr.max(0) as usize, len.clamp(0, 8192) as usize);
                    if let Some(slice) = data.get(p..p.saturating_add(l)) {
                        let text = String::from_utf8_lossy(slice).to_string();
                        if caller.data().logs.len() < 100 {
                            caller.data_mut().logs.push(text);
                        }
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;
    // env.doc_len() -> i32：当前文档字节数（无权限/无文档时 -1）
    linker
        .func_wrap("env", "doc_len", |caller: Caller<'_, Host>| -> i32 {
            caller
                .data()
                .document
                .as_ref()
                .map(|d| d.len() as i32)
                .unwrap_or(-1)
        })
        .map_err(|e| e.to_string())?;
    // env.doc_read(ptr) -> i32：把当前文档 UTF-8 写入插件内存，返回字节数（-1 无权限）
    linker
        .func_wrap(
            "env",
            "doc_read",
            |mut caller: Caller<'_, Host>, ptr: i32| -> i32 {
                let Some(doc) = caller.data().document.clone() else {
                    return -1;
                };
                let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
                    return -1;
                };
                if mem
                    .write(&mut caller, ptr.max(0) as usize, doc.as_bytes())
                    .is_err()
                {
                    return -1;
                }
                doc.len() as i32
            },
        )
        .map_err(|e| e.to_string())?;
    // env.doc_append(ptr, len) -> i32：追加文本到当前文档（无写权限返回 -1）
    linker
        .func_wrap(
            "env",
            "doc_append",
            |mut caller: Caller<'_, Host>, ptr: i32, len: i32| -> i32 {
                if !caller.data().allow_write {
                    return -1;
                }
                let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
                    return -1;
                };
                let data = mem.data(&caller);
                let (p, l) = (ptr.max(0) as usize, len.clamp(0, 65536) as usize);
                let Some(slice) = data.get(p..p.saturating_add(l)) else {
                    return -1;
                };
                let text = String::from_utf8_lossy(slice).to_string();
                caller.data_mut().appended.push_str(&text);
                l as i32
            },
        )
        .map_err(|e| e.to_string())?;
    let instance = linker
        .instantiate(&mut store, &module)
        .map_err(|e| format!("插件启动失败：{e}"))?;
    let func = instance
        .get_typed_func::<(), i32>(&mut store, export)
        .map_err(|_| format!("插件没有导出命令函数 {export}"))?;
    let code = func
        .call(&mut store, ())
        .map_err(|e| format!("插件执行被终止：{e}"))?;
    let host = store.into_data();
    Ok(RunResult {
        code,
        logs: host.logs,
        appended: host.appended,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_wat_and_stops_loop() {
        let dir = std::env::temp_dir().join("eirvan-plugin-runtime-test");
        std::fs::create_dir_all(&dir).unwrap();
        let ok = dir.join("ok.wat");
        std::fs::write(
            &ok,
            r#"(module (import "env" "host_log" (func $log (param i32 i32)))
                 (memory (export "memory") 1)
                 (data (i32.const 0) "hello")
                 (func (export "demo.hello") (result i32) (call $log (i32.const 0) (i32.const 5)) (i32.const 7)))"#,
        )
        .unwrap();
        let r = run_plugin_command(&ok, "demo.hello", None, false).unwrap();
        assert_eq!(r.code, 7);
        assert_eq!(r.logs, vec!["hello".to_string()]);
        let lp = dir.join("loop.wat");
        std::fs::write(
            &lp,
            r#"(module (func (export "x") (result i32) (loop (br 0)) (i32.const 0)))"#,
        )
        .unwrap();
        assert!(run_plugin_command(&lp, "x", None, false).is_err());
        let doc = dir.join("doc.wat");
        std::fs::write(
            &doc,
            r#"(module (import "env" "doc_len" (func $len (result i32)))
                 (memory (export "memory") 1)
                 (func (export "count") (result i32) (call $len)))"#,
        )
        .unwrap();
        assert_eq!(
            run_plugin_command(&doc, "count", Some("你好"), false)
                .unwrap()
                .code,
            6
        );
        assert_eq!(
            run_plugin_command(&doc, "count", None, false).unwrap().code,
            -1
        );
        let wr = dir.join("wr.wat");
        std::fs::write(
            &wr,
            r#"(module (import "env" "doc_append" (func $app (param i32 i32) (result i32)))
                 (memory (export "memory") 1)
                 (data (i32.const 0) "追加一行")
                 (func (export "w") (result i32) (call $app (i32.const 0) (i32.const 12))))"#,
        )
        .unwrap();
        assert_eq!(
            run_plugin_command(&wr, "w", None, true).unwrap().appended,
            "追加一行"
        );
        assert_eq!(run_plugin_command(&wr, "w", None, false).unwrap().code, -1);
    }
}
