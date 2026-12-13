//! Reply bodies, byte for byte as NexusForever's `XmlWriter` writes them (`OmitXmlDeclaration`, `Indent` with an empty
//! indent string and `\n` new lines): one element per line, text-only elements on a single line, empty elements
//! self-closed with a space before `/>`.

/// Error code the client shows as "invalid account name or password" (NexusForever's `ErrorCode`).
pub const INVALID_ACCOUNT_NAME_OR_PASSWORD: u32 = 3002;

#[derive(Debug)]
enum Content {
    Empty,
    Text(String),
    Children(Vec<Element>),
}

#[derive(Debug)]
struct Element {
    name: &'static str,
    attributes: Vec<(&'static str, String)>,
    content: Content,
}

impl Element {
    fn text(name: &'static str, text: impl Into<String>) -> Self {
        Self { name, attributes: Vec::new(), content: Content::Text(text.into()) }
    }

    fn parent(name: &'static str, children: Vec<Element>) -> Self {
        Self { name, attributes: Vec::new(), content: Content::Children(children) }
    }

    fn write(&self, out: &mut String) {
        out.push('<');
        out.push_str(self.name);
        for (name, value) in &self.attributes {
            out.push(' ');
            out.push_str(name);
            out.push_str("=\"");
            escape(value, true, out);
            out.push('"');
        }
        match &self.content {
            Content::Empty => out.push_str(" />"),
            Content::Text(text) => {
                out.push('>');
                escape(text, false, out);
                self.close(out);
            }
            Content::Children(children) => {
                out.push('>');
                for child in children {
                    out.push('\n');
                    child.write(out);
                }
                out.push('\n');
                self.close(out);
            }
        }
    }

    fn close(&self, out: &mut String) {
        out.push_str("</");
        out.push_str(self.name);
        out.push('>');
    }

    fn into_string(self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }
}

fn escape(value: &str, attribute: bool, out: &mut String) {
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

/// `/Auth/LoginStart` and `/Auth/KeyData` replies: `<Reply><KeyData>base64</KeyData></Reply>`.
pub fn key_data(key_data_base64: &str) -> String {
    Element::parent("Reply", vec![Element::text("KeyData", key_data_base64)]).into_string()
}

/// Error reply (status 400). NexusForever leaves `server`, `module`, `line` and `text` at 0.
pub fn error(code: u32) -> String {
    Element {
        name: "Error",
        attributes: vec![
            ("code", code.to_string()),
            ("server", "0".into()),
            ("module", "0".into()),
            ("line", "0".into()),
            ("text", "0".into()),
        ],
        content: Content::Empty,
    }
    .into_string()
}

/// `/Auth/LoginFinish` reply, with NexusForever's fixed values.
pub fn login_finish() -> String {
    Element::parent(
        "Reply",
        vec![
            Element::text("LocationId", ""),
            Element::text("UserId", ""),
            Element::text("UserCenter", "0"),
            Element::text("UserName", ""),
            Element::text("AccessMask", "1"),
        ],
    )
    .into_string()
}

/// `/GameAccount/ListMyAccounts` reply. NexusForever always answers with one game account aliased "lol"; the client
/// only needs one to proceed.
pub fn list_my_accounts() -> String {
    let account = Element::parent(
        "GameAccount",
        vec![Element::text("Alias", "lol"), Element::text("Created", ""), Element::text("GameAccountId", "")],
    );
    let mut reply = Element::parent("Reply", vec![account]);
    reply.attributes.push(("type", "array".into()));
    reply.into_string()
}

/// `/Auth/RequestGameToken` reply: the token as .NET formats a GUID.
pub fn game_token(token: &str) -> String {
    Element::parent("Reply", vec![Element::text("Token", token)]).into_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_text_and_attributes() {
        let mut element = Element::text("A", "<&\">");
        element.attributes.push(("b", "\"&".into()));
        assert_eq!(element.into_string(), "<A b=\"&quot;&amp;\">&lt;&amp;\"&gt;</A>");
    }
}
