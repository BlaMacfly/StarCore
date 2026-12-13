//! The SOAP 1.1 messages of TrinityCore's and AzerothCore's `executeCommand` (gSOAP), read and written.
//!
//! Requests are read leniently: any envelope namespace, any namespace for `executeCommand` (TrinityCore's tools send
//! `urn:TC`, AzerothCore's `urn:AC`), the `command` element in any namespace, with or without `xsi:type`. The answer
//! uses the request's namespace, so that clients written for either server find their `executeCommandResponse`.

/// A request for `executeCommand`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Call {
    /// The namespace of the `executeCommand` element, used again for the response.
    pub(crate) namespace: String,
    /// The text of the `command` element; `None` if there is none.
    pub(crate) command: Option<String>,
}

/// The namespace of a response whose request had none on `executeCommand`.
pub(crate) const DEFAULT_NAMESPACE: &str = "urn:StarCore";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum EnvelopeError {
    #[error("invalid XML: {0}")]
    Xml(String),
    #[error("not a SOAP envelope with a body")]
    NoBody,
    /// gSOAP's text for an unknown operation.
    #[error("Method '{0}' not implemented: method name or namespace not recognized")]
    NotImplemented(String),
}

pub(crate) fn parse(body: &[u8]) -> Result<Call, EnvelopeError> {
    let text = std::str::from_utf8(body).map_err(|error| EnvelopeError::Xml(error.to_string()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // the default options refuse DTDs, hence entity expansion attacks
    let document = roxmltree::Document::parse(text).map_err(|error| EnvelopeError::Xml(error.to_string()))?;
    let root = document.root_element();
    if root.tag_name().name() != "Envelope" {
        return Err(EnvelopeError::NoBody);
    }
    let body =
        root.children().find(|n| n.is_element() && n.tag_name().name() == "Body").ok_or(EnvelopeError::NoBody)?;
    let method = body.children().find(|n| n.is_element()).ok_or(EnvelopeError::NoBody)?;
    if method.tag_name().name() != "executeCommand" {
        let name = match method.lookup_prefix(method.tag_name().namespace().unwrap_or_default()) {
            Some(prefix) if !prefix.is_empty() => format!("{prefix}:{}", method.tag_name().name()),
            _ => method.tag_name().name().to_owned(),
        };
        return Err(EnvelopeError::NotImplemented(name));
    }
    let command = method
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "command")
        .map(|element| element.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).collect::<String>());
    let namespace = method.tag_name().namespace().filter(|ns| !ns.is_empty()).unwrap_or(DEFAULT_NAMESPACE);
    Ok(Call { namespace: namespace.to_owned(), command })
}

/// gSOAP's namespace table, with `ns1` bound to `namespace`.
fn envelope(namespace: &str, body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<SOAP-ENV:Envelope \
         xmlns:SOAP-ENV=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         xmlns:SOAP-ENC=\"http://schemas.xmlsoap.org/soap/encoding/\" \
         xmlns:xsi=\"http://www.w3.org/1999/XMLSchema-instance\" xmlns:xsd=\"http://www.w3.org/1999/XMLSchema\" \
         xmlns:ns1=\"{}\"><SOAP-ENV:Body SOAP-ENV:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">{body}\
         </SOAP-ENV:Body></SOAP-ENV:Envelope>\n",
        escape(namespace)
    )
}

/// `executeCommandResponse` carrying the command's output.
pub(crate) fn response(namespace: &str, result: &str) -> String {
    envelope(
        namespace,
        &format!("<ns1:executeCommandResponse><result>{}</result></ns1:executeCommandResponse>", escape(result)),
    )
}

/// Who a fault blames: `Client` (gSOAP's `soap_sender_fault`) or `Server` (`soap_receiver_fault`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FaultCode {
    Client,
    Server,
}

pub(crate) fn fault(code: FaultCode, string: &str, detail: Option<&str>) -> String {
    let code = match code {
        FaultCode::Client => "SOAP-ENV:Client",
        FaultCode::Server => "SOAP-ENV:Server",
    };
    let detail = detail.map(|d| format!("<detail>{}</detail>", escape(d))).unwrap_or_default();
    envelope(
        DEFAULT_NAMESPACE,
        &format!(
            "<SOAP-ENV:Fault><faultcode>{code}</faultcode><faultstring>{}</faultstring>{detail}</SOAP-ENV:Fault>",
            escape(string)
        ),
    )
}

/// Text for XML content or attributes. Carriage returns are written as `&#xD;` so that clients get the `\r\n` line
/// ends back (an XML parser turns a raw `\r\n` into `\n`); characters XML 1.0 cannot carry are left out.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\r' => escaped.push_str("&#xD;"),
            '\t' | '\n' => escaped.push(c),
            c if (c as u32) < 0x20 || c == '\u{fffe}' || c == '\u{ffff}' => {}
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What PHP's `SoapClient` sends in non-WSDL mode with `'uri' => 'urn:TC'` and `new SoapParam($command,
    /// 'command')`, the usual registration-page code for TrinityCore.
    const PHP_REQUEST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<SOAP-ENV:Envelope xmlns:SOAP-ENV="http://schemas.xmlsoap.org/soap/envelope/" xmlns:ns1="urn:TC" xmlns:xsd="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:SOAP-ENC="http://schemas.xmlsoap.org/soap/encoding/" SOAP-ENV:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><SOAP-ENV:Body><ns1:executeCommand><command xsi:type="xsd:string">account create a@b.c x &amp; y</command></ns1:executeCommand></SOAP-ENV:Body></SOAP-ENV:Envelope>"#;

    #[test]
    fn requests_from_trinitycore_and_azerothcore_tools() {
        assert_eq!(
            parse(PHP_REQUEST.as_bytes()),
            Ok(Call { namespace: "urn:TC".into(), command: Some("account create a@b.c x & y".into()) })
        );
        let azerothcore = r#"<soap:Envelope xmlns:soap="http://schemas.xmlsoap.org/soap/envelope/"><soap:Body>
            <executeCommand xmlns="urn:AC"><command><![CDATA[help]]></command></executeCommand></soap:Body></soap:Envelope>"#;
        assert_eq!(
            parse(azerothcore.as_bytes()),
            Ok(Call { namespace: "urn:AC".into(), command: Some("help".into()) })
        );
        let bare = "<Envelope><Body><executeCommand/></Body></Envelope>";
        assert_eq!(parse(bare.as_bytes()), Ok(Call { namespace: DEFAULT_NAMESPACE.into(), command: None }));
    }

    #[test]
    fn requests_that_are_refused() {
        let other = r#"<e:Envelope xmlns:e="http://schemas.xmlsoap.org/soap/envelope/" xmlns:ns1="urn:TC"><e:Body><ns1:shutdown/></e:Body></e:Envelope>"#;
        assert_eq!(parse(other.as_bytes()), Err(EnvelopeError::NotImplemented("ns1:shutdown".into())));
        assert!(matches!(parse(b"<Envelope><Body>"), Err(EnvelopeError::Xml(_))));
        assert_eq!(parse(b"<Envelope/>"), Err(EnvelopeError::NoBody));
        assert_eq!(parse(b"<html><Body><executeCommand/></Body></html>"), Err(EnvelopeError::NoBody));
        let entities = r#"<!DOCTYPE e [<!ENTITY a "aaaa">]><Envelope><Body><executeCommand><command>&a;</command></executeCommand></Body></Envelope>"#;
        assert!(matches!(parse(entities.as_bytes()), Err(EnvelopeError::Xml(_))), "no DTD");
        assert!(matches!(parse(&[0xff, 0xfe]), Err(EnvelopeError::Xml(_))));
    }

    #[test]
    fn responses_read_back() {
        let xml = response("urn:TC", "Line <1> & \"2\"\r\nend\u{1}\r\n");
        let document = roxmltree::Document::parse(&xml).unwrap();
        let result = document.descendants().find(|n| n.has_tag_name("result")).unwrap();
        assert_eq!(result.text(), Some("Line <1> & \"2\"\r\nend\r\n"));
        let method = result.parent().unwrap();
        assert_eq!(method.tag_name().namespace(), Some("urn:TC"));
        assert_eq!(method.tag_name().name(), "executeCommandResponse");

        let xml =
            fault(FaultCode::Client, "Command can not be empty", Some("The supplied command was an empty string"));
        let document = roxmltree::Document::parse(&xml).unwrap();
        let text = |name| document.descendants().find(|n| n.has_tag_name(name)).and_then(|n| n.text()).unwrap();
        assert_eq!(text("faultcode"), "SOAP-ENV:Client");
        assert_eq!(text("faultstring"), "Command can not be empty");
        assert_eq!(text("detail"), "The supplied command was an empty string");
    }
}
