use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use quick_xml::events::Event;
use winadb_domain::{
    BridgeError, DeviceSerial, DeviceTarget, ErrorCode, LayoutNode, LayoutSnapshot,
};

use crate::process::run_bounded;

const STDERR_CAP: usize = 16 * 1024;
const STDOUT_CAP: usize = 8 * 1024 * 1024;
const DUMP_PATH: &str = "/sdcard/winadb-ui.xml";
const DUMP_TRIES: usize = 3;
const DUMP_PAUSE: Duration = Duration::from_millis(500);

async fn adb(
    executable: &Path,
    serial: &DeviceSerial,
    verb: &str,
    rest: &[&str],
    timeout: Duration,
) -> Result<crate::process::ProcessOutput, BridgeError> {
    let mut arguments = vec![
        std::ffi::OsString::from("-s"),
        std::ffi::OsString::from(serial.as_str()),
        std::ffi::OsString::from(verb),
    ];
    arguments.extend(rest.iter().map(|item| std::ffi::OsString::from(*item)));
    run_bounded(executable, arguments, timeout, STDOUT_CAP, STDERR_CAP).await
}

pub(crate) async fn dump_layout(
    executable: &Path,
    serial: &DeviceSerial,
    timeout: Duration,
) -> Result<LayoutSnapshot, BridgeError> {
    let mut last_message = String::new();
    for attempt in 1..=DUMP_TRIES {
        let dumped = adb(
            executable,
            serial,
            "shell",
            &["uiautomator", "dump", DUMP_PATH],
            timeout,
        )
        .await?;
        let message = String::from_utf8_lossy(&dumped.stdout);
        if dump_confirmed(&message) {
            let xml_bytes =
                adb(executable, serial, "exec-out", &["cat", DUMP_PATH], timeout).await?;
            let _ = adb(
                executable,
                serial,
                "shell",
                &["rm", "-f", DUMP_PATH],
                timeout,
            )
            .await;
            let xml = String::from_utf8_lossy(&xml_bytes.stdout).into_owned();
            return snapshot_from_xml(serial, xml);
        }
        last_message = message.trim().to_owned();
        if attempt < DUMP_TRIES {
            tokio::time::sleep(DUMP_PAUSE).await;
        }
    }
    Err(BridgeError::new(
        ErrorCode::AdbFailed,
        "layout.dump_failed",
        if last_message.is_empty() {
            "uiautomator did not produce a dump".to_owned()
        } else {
            last_message
        },
    ))
}

fn dump_confirmed(message: &str) -> bool {
    let lowered = message.to_ascii_lowercase();
    lowered.contains("dumped")
}

fn snapshot_from_xml(serial: &DeviceSerial, xml: String) -> Result<LayoutSnapshot, BridgeError> {
    let root = parse_hierarchy(&xml)?;
    let captured_at_unix_seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    Ok(LayoutSnapshot {
        target: DeviceTarget::new(serial.clone(), 1),
        root,
        raw_xml: xml,
        captured_at_unix_seconds,
    })
}

/// Parses a uiautomator hierarchy into a node tree.
///
/// Events are collected first, then folded into a tree. Pre-order ids are
/// assigned after the tree is complete so the UI can keep a selection key.
pub fn parse_hierarchy(xml: &str) -> Result<LayoutNode, BridgeError> {
    let events = collect_node_events(xml)?;
    let mut cursor = 0;
    let mut roots = Vec::new();
    while cursor < events.len() {
        roots.push(build_node(&events, &mut cursor)?);
    }
    if roots.len() != 1 {
        return Err(parse_error(if roots.is_empty() {
            "no window nodes found in the hierarchy XML"
        } else {
            "hierarchy XML has more than one root node"
        }));
    }
    let mut root = roots.remove(0);
    stamp_ids(&mut root, &mut 0);
    Ok(root)
}

#[derive(Debug)]
enum NodeEvent {
    Open(LayoutNode),
    Close,
    Leaf(LayoutNode),
}

fn collect_node_events(xml: &str) -> Result<Vec<NodeEvent>, BridgeError> {
    let mut reader = quick_xml::Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut events = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) if element.name().as_ref() == b"node" => {
                events.push(NodeEvent::Open(
                    node_from_start(&element, reader.decoder()).map_err(parse_error)?,
                ));
            }
            Ok(Event::Empty(element)) if element.name().as_ref() == b"node" => {
                events.push(NodeEvent::Leaf(
                    node_from_start(&element, reader.decoder()).map_err(parse_error)?,
                ));
            }
            Ok(Event::End(element)) if element.name().as_ref() == b"node" => {
                events.push(NodeEvent::Close);
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(error) => return Err(parse_error(error.to_string())),
        }
    }
    Ok(events)
}

fn build_node(events: &[NodeEvent], cursor: &mut usize) -> Result<LayoutNode, BridgeError> {
    let Some(event) = events.get(*cursor) else {
        return Err(parse_error("hierarchy XML ends with unclosed nodes"));
    };
    match event {
        NodeEvent::Leaf(node) => {
            *cursor += 1;
            Ok(node.clone())
        }
        NodeEvent::Open(node) => {
            *cursor += 1;
            let mut built = node.clone();
            loop {
                match events.get(*cursor) {
                    Some(NodeEvent::Close) => {
                        *cursor += 1;
                        return Ok(built);
                    }
                    Some(_) => built.children.push(build_node(events, cursor)?),
                    None => return Err(parse_error("hierarchy XML ends with unclosed nodes")),
                }
            }
        }
        NodeEvent::Close => Err(parse_error("hierarchy XML closes more nodes than it opens")),
    }
}

fn stamp_ids(node: &mut LayoutNode, next: &mut usize) {
    node.id = *next;
    *next += 1;
    for child in &mut node.children {
        stamp_ids(child, next);
    }
}

fn node_from_start(
    element: &quick_xml::events::BytesStart<'_>,
    decoder: quick_xml::Decoder,
) -> Result<LayoutNode, String> {
    let mut node = LayoutNode {
        enabled: true,
        ..LayoutNode::default()
    };
    for attribute in element.attributes() {
        let attribute = attribute.map_err(|error| error.to_string())?;
        let key = std::str::from_utf8(attribute.key.as_ref()).unwrap_or("");
        let value = attribute
            .decode_and_unescape_value(decoder)
            .map_err(|error| error.to_string())?
            .into_owned();
        apply_attribute(&mut node, key, &value)?;
    }
    Ok(node)
}

fn apply_attribute(node: &mut LayoutNode, key: &str, value: &str) -> Result<(), String> {
    match key {
        "class" => node.class = value.to_owned(),
        "resource-id" => node.resource_id = value.to_owned(),
        "text" => node.text = value.to_owned(),
        "content-desc" => node.content_description = value.to_owned(),
        "bounds" => node.bounds = decode_bounds(value)?,
        "clickable" => node.clickable = value == "true",
        "scrollable" => node.scrollable = value == "true",
        "enabled" => node.enabled = value == "true",
        "selected" => node.selected = value == "true",
        "focused" => node.focused = value == "true",
        "package" => node.package = value.to_owned(),
        _ => {}
    }
    Ok(())
}

fn decode_bounds(value: &str) -> Result<[i32; 4], String> {
    let trimmed = value.trim();
    let Some(rest) = trimmed.strip_prefix('[') else {
        return Err(format!("unsupported bounds {value:?}"));
    };
    let Some((first, second)) = rest.split_once("][") else {
        return Err(format!("unsupported bounds {value:?}"));
    };
    let second = second
        .strip_suffix(']')
        .ok_or_else(|| format!("unsupported bounds {value:?}"))?;
    let (x1, y1) = parse_pair(first, value)?;
    let (x2, y2) = parse_pair(second, value)?;
    Ok([x1, y1, x2.saturating_sub(x1), y2.saturating_sub(y1)])
}

fn parse_pair(pair: &str, original: &str) -> Result<(i32, i32), String> {
    let (left, right) = pair
        .split_once(',')
        .ok_or_else(|| format!("unsupported bounds {original:?}"))?;
    let x = left
        .trim()
        .parse::<i32>()
        .map_err(|error| error.to_string())?;
    let y = right
        .trim()
        .parse::<i32>()
        .map_err(|error| error.to_string())?;
    Ok((x, y))
}

fn parse_error(detail: impl Into<String>) -> BridgeError {
    BridgeError::new(ErrorCode::Internal, "layout.parse_failed", detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy rotation="0">
  <node index="0" text="" resource-id="" class="android.widget.FrameLayout"
        package="com.example" content-desc="" checkable="false" checked="false"
        clickable="false" enabled="true" focusable="false" focused="false"
        scrollable="false" long-clickable="false" password="false" selected="false"
        bounds="[0,0][1080,2400]">
    <node index="1" text="Hello" resource-id="com.example:id/title"
          class="android.widget.TextView" package="com.example" content-desc="greet"
          clickable="true" enabled="true" focused="true" scrollable="true"
          bounds="[24,96][540,192]" />
    <node index="2" text="" resource-id="" class="android.widget.Button"
          package="com.example" content-desc="" clickable="true" enabled="false"
          bounds="[24,200][1056,296]" />
  </node>
</hierarchy>"#;

    #[test]
    fn hierarchy_xml_becomes_a_preorder_tree() {
        let root = parse_hierarchy(SAMPLE).expect("parses");
        assert_eq!(root.class, "android.widget.FrameLayout");
        assert_eq!(root.bounds, [0, 0, 1080, 2400]);
        assert_eq!(root.children.len(), 2);
        let title = &root.children[0];
        assert_eq!(title.text, "Hello");
        assert_eq!(title.resource_id, "com.example:id/title");
        assert_eq!(title.content_description, "greet");
        assert!(title.clickable && title.focused && title.scrollable);
        assert_eq!(title.bounds, [24, 96, 516, 96]);
        assert!(!root.children[1].enabled);
        assert_eq!(root.count(), 3);
        assert_eq!(root.id, 0);
        assert_eq!(root.children[0].id, 1);
        assert_eq!(root.children[1].id, 2);
    }

    #[test]
    fn hierarchy_parser_rejects_broken_documents() {
        assert!(parse_hierarchy("not xml at all").is_err());
        assert!(parse_hierarchy("<hierarchy></hierarchy>").is_err());
        assert!(parse_hierarchy("<hierarchy><node bounds=\"[0,0][1,1]\"></hierarchy>").is_err());
    }

    #[test]
    fn bounds_become_origin_plus_size() {
        assert_eq!(decode_bounds("[10,20][30,60]"), Ok([10, 20, 20, 40]));
        assert!(decode_bounds("junk").is_err());
    }

    #[test]
    fn nested_empty_and_open_nodes_mix() {
        let xml = r#"<hierarchy>
          <node class="root" bounds="[0,0][10,10]">
            <node class="child" bounds="[1,1][2,2]"></node>
          </node>
        </hierarchy>"#;
        let root = parse_hierarchy(xml).expect("parses");
        assert_eq!(root.class, "root");
        assert_eq!(root.children[0].class, "child");
        assert_eq!(root.children[0].id, 1);
    }
}
