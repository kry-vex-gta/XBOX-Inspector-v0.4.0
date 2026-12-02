//! Minimal JSON emission helpers (std-only).

use uee_core::{Lifecycle, UeeError};

pub fn js(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

pub fn err(e: &UeeError) -> String {
    format!(
        "{{\"ok\":false,\"error\":{},\"detail\":{}}}",
        js(e.code()),
        js(e.detail())
    )
}

pub fn trace(l: &Lifecycle) -> String {
    let items: Vec<String> = l
        .trace()
        .iter()
        .map(|e| {
            format!(
                "{{\"seq\":{},\"from\":{},\"to\":{},\"detail\":{},\"error\":{}}}",
                e.seq,
                js(e.from.name()),
                js(e.to.name()),
                js(&e.detail),
                e.error_code.map(js).unwrap_or_else(|| "null".into())
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}
