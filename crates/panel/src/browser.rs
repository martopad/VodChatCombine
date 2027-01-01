//! The few browser features the panel uses.
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use vcc_core::{
    Now,
    api::{Ask, Net},
};
use wasm_bindgen::{JsCast, prelude::*};
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortSignal, Document, Headers, HtmlElement, RequestCredentials, RequestInit, Response, Window};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["browser", "runtime"], js_name = sendMessage, catch)]
    async fn send_message(m: &JsValue) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_namespace = ["browser", "storage", "local"], js_name = get, catch)]
    async fn storage_get(keys: &JsValue) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_namespace = ["browser", "storage", "local"], js_name = set, catch)]
    async fn storage_set(items: &JsValue) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_namespace = ["browser", "storage", "local"], js_name = remove, catch)]
    async fn storage_remove(key: &JsValue) -> Result<JsValue, JsValue>;
}

pub fn window() -> Window {
    web_sys::window().expect("no window")
}
pub fn document() -> Document {
    window().document().expect("no document")
}
/// An element of panel.html, which ships with this code.
pub fn el(id: &str) -> HtmlElement {
    document().get_element_by_id(id).unwrap_or_else(|| panic!("no #{id}")).unchecked_into()
}
/// A crash ends the panel, so say so instead of standing still.
pub fn show_crash(what: &str) {
    web_sys::console::error_1(&JsValue::from_str(&format!("VodChatCombine stopped: {what}")));
    let status = web_sys::window().and_then(|w| w.document()).and_then(|d| d.get_element_by_id("status"));
    if let Some(s) = status {
        s.set_text_content(Some("The combined chat stopped working. Reload the page to start it again."));
    }
}
pub fn now() -> Now {
    Now(js_sys::Date::now() as i64)
}

pub async fn sleep(ms: i32) {
    let p = js_sys::Promise::new(&mut |ok, _| {
        let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(&ok, ms);
    });
    let _ = JsFuture::from(p).await;
}

fn to_js(v: &impl Serialize) -> JsValue {
    serde_json::to_string(v).ok().and_then(|s| js_sys::JSON::parse(&s).ok()).unwrap_or(JsValue::NULL)
}
fn from_js<T: DeserializeOwned>(v: &JsValue) -> Option<T> {
    serde_json::from_str(&js_sys::JSON::stringify(v).ok()?.as_string()?).ok()
}

/// Sends a request to background.js.
pub async fn background<T: DeserializeOwned>(msg: &Value) -> Option<T> {
    from_js(&send_message(&to_js(msg)).await.ok()?)
}

pub async fn load_storage() -> std::collections::HashMap<String, String> {
    match storage_get(&JsValue::NULL).await {
        Ok(v) => from_js(&v).unwrap_or_default(),
        Err(_) => Default::default(),
    }
}
pub fn save(key: String, value: Option<String>) {
    wasm_bindgen_futures::spawn_local(async move {
        let _ = match value {
            Some(v) => storage_set(&to_js(&serde_json::json!({ key: v }))).await,
            None => storage_remove(&JsValue::from_str(&key)).await,
        };
    });
}

/// Asks the two sites through the browser.
pub struct Fetch;

impl Net for Fetch {
    /// Requests carry no cookies, so they are never tied to the user's accounts.
    async fn ask(&self, ask: Ask) -> Result<Value, String> {
        let run = async {
            let (init, headers) = (RequestInit::new(), Headers::new()?);
            init.set_credentials(RequestCredentials::Omit);
            init.set_signal(Some(&AbortSignal::timeout_with_u32(15_000)));
            if let Some(b) = ask.body {
                init.set_method("POST");
                headers.set("Content-Type", "application/json")?;
                init.set_body(&JsValue::from_str(&b.to_string()));
            }
            if let Some(c) = ask.client_id {
                headers.set("Client-ID", c)?;
            }
            init.set_headers(&headers);
            let r: Response = JsFuture::from(window().fetch_with_str_and_init(&ask.url, &init)).await?.dyn_into()?;
            let text = JsFuture::from(r.text()?).await?.as_string().unwrap_or_default();
            Ok::<_, JsValue>((r.status(), text))
        };
        let (status, text) = run.await.map_err(|_| "no connection".to_string())?;
        if status != 200 {
            return Err(format!("error {status}"));
        }
        serde_json::from_str(&text).map_err(|_| "unreadable answer".into())
    }
}
