//! One plugin in its own QuickJS runtime: memory limit, execution time limit, and nothing but the
//! `oxelis` object (log, http, settings, registries) to reach the outside world.

use crate::manifest::{Manifest, Trust};
use crate::ml::{Ml, Tensor};
use oxelis_translate::Http;
use rquickjs::{CatchResultExt, Context, Function, Object, Promise, Runtime};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What a plugin has registered with the app.
#[derive(Clone, Debug, PartialEq)]
pub struct Registration {
    /// `translate`, `ocr`, `command`, `button`, `panel`, `theme`, `layout`, `hide`
    pub kind: String,
    pub id: String,
    pub name: String,
    /// Extra description for the editor (`button`, `panel`, `theme`, `layout`, `hide`); `null` otherwise.
    pub data: Value,
}

/// Resource limits of one plugin.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub memory_bytes: usize,
    /// One call into the plugin (a translation, a command) may run this long, network time included.
    pub call_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self { memory_bytes: 48 * 1024 * 1024, call_timeout: Duration::from_secs(60) }
    }
}

/// The `oxelis` object and the loader, in JavaScript. Written once, small on purpose.
const SHIM: &str = r#"
(function () {
  const reg = { translate: {}, ocr: {}, command: {}, button: {}, panel: {} };
  let ctx = {};
  const reqs = (r) => __host.request(JSON.stringify(r));
  const plain = (o) => JSON.parse(JSON.stringify(o));
  const handlers = {};
  const need = (cond, what) => { if (!cond) throw new Error(what); };
  const api = {
    log: (...a) => __host.log(a.map(x => typeof x === 'string' ? x : JSON.stringify(x)).join(' ')),
    http: {
      fetch(url, init) {
        init = init || {};
        const r = JSON.parse(__host.http(JSON.stringify({
          url: String(url), method: init.method || 'GET', headers: init.headers || {},
          body: init.body == null ? null : String(init.body),
        })));
        if (r.error) throw new Error(r.error);
        return { status: r.status, ok: r.status >= 200 && r.status < 300, text: r.body, json() { return JSON.parse(r.body); } };
      },
      fetchAll(requests) {
        const list = requests.map(q => ({
          url: String(q.url), method: q.method || 'GET', headers: q.headers || {}, body: q.body == null ? null : String(q.body),
        }));
        return JSON.parse(__host.httpAll(JSON.stringify(list))).map(r => r.error ? { error: r.error } : {
          status: r.status, ok: r.status >= 200 && r.status < 300, text: r.body, json() { return JSON.parse(r.body); },
        });
      },
    },
    // fetchAll([{url, ...}, ...]): the requests run at the same time (up to four); the answers come back in order
    // and a failed one is { error } instead of throwing, so one failure does not lose the others
    // t('key', ...args): the plugin's own text in the user's language (from locales/<code>.lang), English when
    // the language has no such key, the key itself when there is none; {0} {1} are replaced by the arguments
    t(key, ...args) {
      const s = __host.string(String(key));
      let out = s === undefined ? String(key) : s;
      args.forEach((a, i) => { out = out.split('{' + i + '}').join(String(a)); });
      return out;
    },
    ml: {
      // load('model.onnx') -> { inputs, outputs, run(feeds, wanted?) }; needs permissions.ml in the manifest.
      // A tensor is { dtype: 'float32'|'int64'|'int32'|'uint8'|'bool', shape: [...], data: [flat numbers] }.
      load(path) {
        const info = JSON.parse(__host.mlLoad(String(path)));
        if (info.error) throw new Error(info.error);
        return Object.freeze({
          inputs: info.inputs, outputs: info.outputs,
          run(feeds, wanted) {
            const r = JSON.parse(__host.mlRun(info.id, JSON.stringify({ feeds, wanted: wanted || [] })));
            if (r.error) throw new Error(r.error);
            return r.outputs;
          },
        });
      },
    },
    settings: { get(key) { const v = __host.setting(String(key)); return v === undefined ? null : v; } },
    services: {
      translate: { register(def) {
        need(def && typeof def.id === 'string' && typeof def.translate === 'function', 'translate.register needs {id, translate(texts, from, to)}');
        reg.translate[def.id] = def; __host.register('translate', def.id, def.name || def.id);
      } },
      ocr: { register(def) {
        need(def && typeof def.id === 'string' && typeof def.recognize === 'function', 'ocr.register needs {id, recognize(image)}');
        reg.ocr[def.id] = def; __host.register('ocr', def.id, def.name || def.id);
      } },
    },
    commands: { add(def) {
      need(def && typeof def.id === 'string' && typeof def.run === 'function', 'commands.add needs {id, name, run()}');
      reg.command[def.id] = def; __host.register('command', def.id, def.name || def.id);
    } },
    ui: {
      // addButton({ id, group: 'draw'|'history'|'local'|'recognize'|'output', icon: 'text glyph', tip, when?: 'editing'|'result'|'always', run(state) })
      addButton(def) {
        need(def && typeof def.id === 'string' && typeof def.run === 'function', 'ui.addButton needs {id, icon, tip, run()}');
        reg.button[def.id] = def;
        __host.registerData('button', def.id, def.tip || def.id, JSON.stringify({ group: def.group || 'output', icon: String(def.icon || '?').slice(0, 2), tip: def.tip || def.id, toggle: !!def.toggle, when: ['editing', 'result'].includes(def.when) ? def.when : 'always' }));
      },
      // addPanel({ id, title, anchor: 'right'|'bottom', render(state) -> string[] }): a text panel next to the selection
      addPanel(def) {
        need(def && typeof def.id === 'string' && typeof def.render === 'function', 'ui.addPanel needs {id, title, render()}');
        reg.panel[def.id] = def;
        __host.registerData('panel', def.id, def.title || def.id, JSON.stringify({ anchor: def.anchor === 'bottom' ? 'bottom' : 'right', toggle: def.toggle !== false, icon: String(def.icon || '▤').slice(0, 2), group: def.group || 'recognize', when: ['editing', 'result'].includes(def.when) ? def.when : 'always' }));
      },
      // hide(['eraser', 'star']): built-in buttons the user does not want
      hide(ids) { need(Array.isArray(ids), 'ui.hide needs a list of ids'); __host.registerData('hide', 'hide', 'hide', JSON.stringify(ids.map(String))); },
    },
    // theme.set({ accent, panel, text, bar, ... }) colours as '#rrggbb'; layout.set({ iconSize, barPosition: 'top'|'bottom', groups: [...] })
    theme: { set(t) { need(t && typeof t === 'object', 'theme.set needs an object'); __host.registerData('theme', 'theme', 'theme', JSON.stringify(t)); } },
    layout: { set(l) { need(l && typeof l === 'object', 'layout.set needs an object'); __host.registerData('layout', 'layout', 'layout', JSON.stringify(l)); } },
    app: {
      notify(text) { reqs({ type: 'notify', text: String(text) }); },
      copy(text) { reqs({ type: 'copy', text: String(text) }); },
      // run('copy_image'|'save'|'pin'|'ocr'|'translate'|'close'): a built-in action of the editor
      run(action) { reqs({ type: 'run', action: String(action) }); },
      text() { return ctx.text == null ? null : String(ctx.text); },
      translation() { return ctx.translation == null ? null : String(ctx.translation); },
      selection() { return ctx.selection ? plain(ctx.selection) : null; },
      lines() { return ctx.lines ? plain(ctx.lines) : null; },
    },
    on(event, fn) { need(typeof fn === 'function', 'on(event, fn)'); (handlers[event] = handlers[event] || []).push(fn); },
  };
  globalThis.oxelis = Object.freeze(api);
  globalThis.__load = async function (src) {
    const module = { exports: {} };
    new Function('module', 'exports', 'oxelis', src)(module, module.exports, globalThis.oxelis);
    let P = module.exports;
    if (P && P.default) P = P.default;
    const instance = (typeof P === 'function')
      ? (P.prototype && typeof P.prototype.onload === 'function' ? new P(globalThis.oxelis) : P(globalThis.oxelis))
      : P;
    if (instance && typeof instance.onload === 'function') await instance.onload(globalThis.oxelis);
    return 'null';
  };
  globalThis.__call = async function (kind, id, args) {
    const a = JSON.parse(args);
    if (kind === 'translate') {
      const d = reg.translate[id]; need(d, 'no such translator: ' + id);
      const out = await d.translate(a.texts, a.from, a.to);
      need(Array.isArray(out) && out.length === a.texts.length && out.every(x => typeof x === 'string'), 'translate() must return one string per text');
      return JSON.stringify(out);
    }
    if (kind === 'command') {
      const d = reg.command[id]; need(d, 'no such command: ' + id);
      const out = await d.run(a);
      return JSON.stringify(out === undefined ? null : out);
    }
    if (kind === 'context') { ctx = a; return 'null'; }
    if (kind === 'button') {
      const d = reg.button[id]; need(d, 'no such button: ' + id);
      await d.run(a);
      return 'null';
    }
    if (kind === 'panel') {
      const d = reg.panel[id]; need(d, 'no such panel: ' + id);
      const out = await d.render(a);
      need(Array.isArray(out), 'panel render() must return a list of lines');
      return JSON.stringify(out.map(String));
    }
    if (kind === 'event') {
      // a handler may return a replacement payload (OCR post-processing); the last one wins
      let cur = a, changed = false;
      for (const fn of handlers[id] || []) { const r = await fn(cur); if (r !== undefined) { cur = (Array.isArray(r) && cur && Array.isArray(cur.lines)) ? Object.assign({}, cur, { lines: r }) : r; changed = true; } }
      return changed ? JSON.stringify(cur) : 'null';
    }
    throw new Error('unknown call ' + kind);
  };
})();
"#;

/// Host name of an `https://` URL; `None` for anything else (other schemes, userinfo, no host).
pub fn https_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = authority.rsplit_once(':').map_or(authority, |(h, port)| if port.bytes().all(|c| c.is_ascii_digit()) { h } else { authority });
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// Host of the URL a plugin wants to reach: any `https://` address, or `http://` to this very
/// machine (`localhost`, `127.0.0.1`) for servers the user runs himself (for example Ollama or MTranServer).
/// Plain http to anything else is refused: nothing leaves the machine unencrypted.
pub fn request_host(url: &str) -> Option<String> {
    if let Some(rest) = url.strip_prefix("http://") {
        let authority = rest.split(['/', '?', '#']).next()?;
        let host = authority.rsplit_once(':').map_or(authority, |(h, port)| if port.bytes().all(|c| c.is_ascii_digit()) { h } else { authority });
        let host = host.to_ascii_lowercase();
        return matches!(host.as_str(), "localhost" | "127.0.0.1").then_some(host);
    }
    https_host(url)
}

/// One request of a plugin: only `https://`, only hosts the manifest declares.
fn fetch_one(plugin_id: &str, perms: &crate::manifest::Permissions, http: &(dyn Http + Send + Sync), req: &Value) -> Result<Value, String> {
    let url = req["url"].as_str().ok_or("fetch: no url")?;
    let host = request_host(url).ok_or_else(|| format!("fetch: only https:// URLs (or http:// to localhost) are allowed ({url})"))?;
    if !perms.net_allows(&host) {
        return Err(format!("permission denied: plugin {plugin_id} may not contact {host} (declare it in manifest permissions.net)"));
    }
    let method = req["method"].as_str().unwrap_or("GET").to_ascii_uppercase();
    let headers: Vec<(String, String)> = req["headers"]
        .as_object()
        .map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string())).collect())
        .unwrap_or_default();
    let body = req["body"].as_str().map(|b| b.as_bytes().to_vec());
    let (status, bytes) = http.request_full(&method, url, &headers, body.as_deref())?;
    Ok(json!({ "status": status, "body": String::from_utf8_lossy(&bytes) }))
}

/// A model path given by a plugin: relative, inside the plugin folder, an existing `.onnx` file.
fn safe_model_path(dir: &std::path::Path, rel: &str) -> Result<std::path::PathBuf, String> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') || rel.contains(':') || rel.split('/').any(|p| p == "..") {
        return Err(format!("model path {rel:?} must be a path inside the plugin folder"));
    }
    if !rel.to_ascii_lowercase().ends_with(".onnx") {
        return Err("only .onnx models can be loaded".into());
    }
    let file = dir.join(rel);
    // resolve links: the real file must still be inside the real plugin folder
    let (real_dir, real_file) = (dir.canonicalize().map_err(|e| e.to_string())?, file.canonicalize().map_err(|_| format!("model {rel:?} not found"))?);
    if !real_file.starts_with(&real_dir) {
        return Err(format!("model path {rel:?} leaves the plugin folder"));
    }
    Ok(real_file)
}

pub struct Plugin {
    pub manifest: Manifest,
    pub trust: Trust,
    rt: Runtime,
    ctx: Context,
    deadline_ms: Arc<AtomicU64>,
    started: Instant,
    limits: Limits,
    registered: Rc<RefCell<Vec<Registration>>>,
    requests: Rc<RefCell<Vec<Value>>>,
}

impl Plugin {
    /// Starts the plugin: creates its runtime, runs `main.js` (`source`) and its `onload`.
    /// `settings` are the user's values for the settings the manifest declares.
    pub fn load(
        manifest: Manifest,
        trust: Trust,
        source: &str,
        http: Arc<dyn Http + Send + Sync>,
        settings: HashMap<String, String>,
        limits: Limits,
    ) -> Result<Plugin, String> {
        Self::load_with_ml(manifest, trust, source, http, settings, limits, None)
    }

    /// `load`, with an inference engine and the plugin's folder for `oxelis.ml` (which also needs
    /// `permissions.ml` in the manifest).
    pub fn load_with_ml(
        manifest: Manifest,
        trust: Trust,
        source: &str,
        http: Arc<dyn Http + Send + Sync>,
        settings: HashMap<String, String>,
        limits: Limits,
        ml: Option<(std::path::PathBuf, Arc<dyn Ml>)>,
    ) -> Result<Plugin, String> {
        Self::load_full(manifest, trust, source, http, settings, limits, ml, HashMap::new())
    }

    /// `load_with_ml`, with the plugin's own texts for the user's language (`oxelis.t`), see
    /// `Found::strings`.
    #[allow(clippy::too_many_arguments)]
    pub fn load_full(
        manifest: Manifest,
        trust: Trust,
        source: &str,
        http: Arc<dyn Http + Send + Sync>,
        settings: HashMap<String, String>,
        limits: Limits,
        ml: Option<(std::path::PathBuf, Arc<dyn Ml>)>,
        strings: HashMap<String, String>,
    ) -> Result<Plugin, String> {
        let rt = Runtime::new().map_err(|e| format!("runtime: {e}"))?;
        rt.set_memory_limit(limits.memory_bytes);
        rt.set_max_stack_size(1024 * 1024);
        let deadline_ms = Arc::new(AtomicU64::new(0));
        let started = Instant::now();
        {
            let deadline = deadline_ms.clone();
            rt.set_interrupt_handler(Some(Box::new(move || {
                let d = deadline.load(Ordering::Relaxed);
                d != 0 && started.elapsed().as_millis() as u64 > d
            })));
        }
        let ctx = Context::full(&rt).map_err(|e| format!("context: {e}"))?;
        let registered: Rc<RefCell<Vec<Registration>>> = Rc::new(RefCell::new(Vec::new()));

        let mut values: HashMap<String, String> = manifest.settings.iter().filter(|s| s.kind.stores()).map(|s| (s.key.clone(), s.default.clone())).collect();
        values.extend(settings);
        let id = manifest.id.clone();
        let mut perms = manifest.permissions.clone();
        // hosts the user typed into settings (an API address) are reachable too
        for key in &manifest.permissions.net_from_settings {
            if let Some(host) = values.get(key).and_then(|v| request_host(v)) {
                if !perms.net.contains(&host) {
                    perms.net.push(host);
                }
            }
        }
        let requests: Rc<RefCell<Vec<Value>>> = Rc::new(RefCell::new(Vec::new()));
        let reg_list = registered.clone();
        let reg_data = registered.clone();
        let req_list = requests.clone();
        let plugin_id = manifest.id.clone();
        let plugin_id2 = manifest.id.clone();
        ctx.with(|ctx| -> Result<(), String> {
            let host = Object::new(ctx.clone()).map_err(|e| e.to_string())?;
            let log_id = id.clone();
            host.set("log", Function::new(ctx.clone(), move |line: String| eprintln!("[plugin {log_id}] {line}")).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            host.set(
                "string",
                Function::new(ctx.clone(), move |key: String| -> Option<String> { strings.get(&key).cloned() }).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            host.set(
                "setting",
                Function::new(ctx.clone(), move |key: String| -> Option<String> { values.get(&key).cloned() }).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            host.set(
                "register",
                Function::new(ctx.clone(), move |kind: String, rid: String, name: String| {
                    reg_list.borrow_mut().push(Registration { kind, id: rid, name, data: Value::Null });
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            host.set(
                "registerData",
                Function::new(ctx.clone(), move |kind: String, rid: String, name: String, data: String| {
                    let data = serde_json::from_str(&data).unwrap_or(Value::Null);
                    let mut list = reg_data.borrow_mut();
                    // theme / layout / hide are single: the latest call replaces the earlier one
                    list.retain(|r| !(r.kind == kind && r.id == rid));
                    list.push(Registration { kind, id: rid, name, data });
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            host.set(
                "request",
                Function::new(ctx.clone(), move |req: String| {
                    let mut q = req_list.borrow_mut();
                    // a plugin cannot flood the UI
                    if q.len() < 64 {
                        if let Ok(v) = serde_json::from_str(&req) {
                            q.push(v);
                        }
                    }
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            let http1 = http.clone();
            let perms1 = perms.clone();
            let id1 = plugin_id.clone();
            host.set(
                "http",
                Function::new(ctx.clone(), move |request: String| -> String {
                    let answer = serde_json::from_str::<Value>(&request)
                        .map_err(|e| format!("bad request: {e}"))
                        .and_then(|req| fetch_one(&id1, &perms1, http1.as_ref(), &req));
                    match answer {
                        Ok(v) => v.to_string(),
                        Err(e) => json!({ "error": e }).to_string(),
                    }
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            host.set(
                "httpAll",
                Function::new(ctx.clone(), move |requests: String| -> String {
                    let list: Vec<Value> = serde_json::from_str(&requests).unwrap_or_default();
                    let lanes = list.len().clamp(1, 4);
                    let answers: Vec<Value> = std::thread::scope(|scope| {
                        let handles: Vec<_> = (0..lanes)
                            .map(|lane| {
                                let (list, http, perms, id) = (&list, &http, &perms, &plugin_id);
                                scope.spawn(move || {
                                    list.iter()
                                        .enumerate()
                                        .filter(|(i, _)| i % lanes == lane)
                                        .map(|(i, req)| (i, fetch_one(id, perms, http.as_ref(), req).unwrap_or_else(|e| json!({ "error": e }))))
                                        .collect::<Vec<_>>()
                                })
                            })
                            .collect();
                        let mut out = vec![Value::Null; list.len()];
                        for h in handles {
                            for (i, v) in h.join().unwrap_or_default() {
                                out[i] = v;
                            }
                        }
                        out
                    });
                    Value::Array(answers).to_string()
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            let ml_perm = manifest.permissions.ml;
            let ml_load = ml.clone();
            let ml_id = plugin_id2.clone();
            let mine: Rc<RefCell<Vec<u32>>> = Rc::new(RefCell::new(Vec::new()));
            let mine_load = mine.clone();
            host.set(
                "mlLoad",
                Function::new(ctx.clone(), move |path: String| -> String {
                    let r = (|| -> Result<Value, String> {
                        if !ml_perm {
                            return Err(format!("permission denied: plugin {ml_id} may not run models (set permissions.ml in its manifest)"));
                        }
                        let (dir, engine) = ml_load.as_ref().ok_or("this app has no inference engine (install an OCR model pack for the ONNX Runtime library)")?;
                        if mine_load.borrow().len() >= 8 {
                            return Err("a plugin may load at most 8 models".into());
                        }
                        let file = safe_model_path(dir, &path)?;
                        let info = engine.load(&file)?;
                        mine_load.borrow_mut().push(info.id);
                        Ok(json!({ "id": info.id, "inputs": info.inputs, "outputs": info.outputs }))
                    })();
                    r.unwrap_or_else(|e| json!({ "error": e })).to_string()
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            let ml_run = ml.clone();
            host.set(
                "mlRun",
                Function::new(ctx.clone(), move |id: u32, request: String| -> String {
                    let r = (|| -> Result<Value, String> {
                        let (_, engine) = ml_run.as_ref().ok_or("no inference engine")?;
                        if !mine.borrow().contains(&id) {
                            return Err("that model was not loaded by this plugin".into());
                        }
                        let req: Value = serde_json::from_str(&request).map_err(|e| e.to_string())?;
                        let feeds: Vec<(String, Tensor)> = req["feeds"]
                            .as_object()
                            .ok_or("run needs an object of named tensors")?
                            .iter()
                            .map(|(k, v)| Tensor::from_json(v).map(|t| (k.clone(), t)).map_err(|e| format!("input {k:?}: {e}")))
                            .collect::<Result<_, _>>()?;
                        let wanted: Vec<String> = req["wanted"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect();
                        let out = engine.run(id, &feeds, &wanted)?;
                        Ok(json!({ "outputs": out.into_iter().map(|(k, t)| (k, t.to_json())).collect::<serde_json::Map<_, _>>() }))
                    })();
                    r.unwrap_or_else(|e| json!({ "error": e })).to_string()
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            ctx.globals().set("__host", host).map_err(|e| e.to_string())?;
            ctx.eval::<(), _>(SHIM).catch(&ctx).map_err(|e| format!("shim: {e}"))?;
            Ok(())
        })?;

        let plugin = Plugin { manifest, trust, rt, ctx, deadline_ms, started, limits, registered, requests };
        plugin.run("load", |ctx| {
            let f: Function = ctx.globals().get("__load").map_err(|e| e.to_string())?;
            let p: Promise = f.call((source.to_string(),)).catch(ctx).map_err(|e| e.to_string())?;
            p.finish::<String>().catch(ctx).map_err(|e| e.to_string())
        })?;
        Ok(plugin)
    }

    /// Runs `f` with the time limit armed.
    fn run(&self, what: &str, f: impl FnOnce(&rquickjs::Ctx<'_>) -> Result<String, String>) -> Result<String, String> {
        self.deadline_ms.store(self.started.elapsed().as_millis() as u64 + self.limits.call_timeout.as_millis() as u64, Ordering::Relaxed);
        let out = self.ctx.with(|ctx| f(&ctx));
        self.deadline_ms.store(0, Ordering::Relaxed);
        out.map_err(|e| format!("plugin {} ({what}): {e}", self.manifest.id))
    }

    /// Everything the plugin registered while loading.
    pub fn registrations(&self) -> Vec<Registration> {
        self.registered.borrow().clone()
    }

    /// What the plugin asked the editor to do since the last call (notify, copy, run an action).
    pub fn take_requests(&self) -> Vec<Value> {
        std::mem::take(&mut *self.requests.borrow_mut())
    }

    /// Tells the plugin what the editor shows now (`text`, `translation`, `selection`, `lines`);
    /// `oxelis.app.text()` and friends read it.
    pub fn set_context(&self, ctx: &Value) -> Result<(), String> {
        self.call("context", "", ctx).map(|_| ())
    }

    /// Calls `kind` (`translate`, `command`, `event`) `id` with JSON arguments; returns JSON.
    pub fn call(&self, kind: &str, id: &str, args: &Value) -> Result<Value, String> {
        let text = self.run(kind, |ctx| {
            let f: Function = ctx.globals().get("__call").map_err(|e| e.to_string())?;
            let p: Promise = f.call((kind.to_string(), id.to_string(), args.to_string())).catch(ctx).map_err(|e| e.to_string())?;
            p.finish::<String>().catch(ctx).map_err(|e| e.to_string())
        })?;
        serde_json::from_str(&text).map_err(|e| format!("plugin {}: bad answer: {e}", self.manifest.id))
    }

    /// Asks translator `id` of this plugin to translate `texts`.
    pub fn translate(&self, id: &str, texts: &[String], from: Option<&str>, to: &str) -> Result<Vec<String>, String> {
        let v = self.call("translate", id, &json!({ "texts": texts, "from": from, "to": to }))?;
        v.as_array()
            .ok_or_else(|| "translator did not return a list".to_string())?
            .iter()
            .map(|x| x.as_str().map(str::to_string).ok_or_else(|| "translator returned a non-string".to_string()))
            .collect()
    }

    /// The memory the runtime uses now, in bytes (for the plugin manager's page).
    pub fn memory_used(&self) -> usize {
        self.rt.memory_usage().memory_used_size as usize
    }
}

/// A translator of a plugin as an engine of the translation pipeline.
pub struct PluginEngine<'a> {
    pub plugin: &'a Plugin,
    pub translator: String,
}

impl oxelis_translate::Engine for PluginEngine<'_> {
    fn name(&self) -> &str {
        &self.translator
    }

    fn translate(&mut self, texts: &[String], from: Option<&str>, to: &str) -> Result<Vec<String>, oxelis_translate::Error> {
        self.plugin.translate(&self.translator, texts, from, to).map_err(oxelis_translate::Error)
    }
}
