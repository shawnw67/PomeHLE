/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Small XML DOM used by the ARM64 TouchXML compatibility layer.
//!
//! The 32-bit path gets this from the libxml2 wrapper. The 64-bit prototype
//! only needs the subset of TouchXML used by the bundled `.form` files, so a
//! tree built with `quick-xml` keeps the host dependency surface small.

use quick_xml::events::Event;
use quick_xml::Reader;

#[derive(Debug, Default)]
pub struct XmlNode {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<usize>,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct XmlDocument {
    pub nodes: Vec<XmlNode>,
    pub root: usize,
}

impl XmlDocument {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut reader = Reader::from_str(text);
        reader.config_mut().trim_text(true);
        let mut document = XmlDocument::default();
        let mut stack: Vec<usize> = Vec::new();
        let mut saw_root = false;
        loop {
            match reader.read_event() {
                Ok(Event::Start(start)) => {
                    let name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
                    let mut node = XmlNode {
                        name,
                        ..XmlNode::default()
                    };
                    for attribute in start.attributes().flatten() {
                        let key = String::from_utf8_lossy(attribute.key.as_ref()).into_owned();
                        let value = attribute
                            .unescape_value()
                            .map(|value| value.into_owned())
                            .unwrap_or_default();
                        node.attributes.push((key, value));
                    }
                    let index = document.nodes.len();
                    document.nodes.push(node);
                    if let Some(parent) = stack.last().copied() {
                        document.nodes[parent].children.push(index);
                    } else if !saw_root {
                        document.root = index;
                        saw_root = true;
                    }
                    stack.push(index);
                }
                Ok(Event::Empty(start)) => {
                    let name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
                    let mut node = XmlNode {
                        name,
                        ..XmlNode::default()
                    };
                    for attribute in start.attributes().flatten() {
                        let key = String::from_utf8_lossy(attribute.key.as_ref()).into_owned();
                        let value = attribute
                            .unescape_value()
                            .map(|value| value.into_owned())
                            .unwrap_or_default();
                        node.attributes.push((key, value));
                    }
                    let index = document.nodes.len();
                    document.nodes.push(node);
                    if let Some(parent) = stack.last().copied() {
                        document.nodes[parent].children.push(index);
                    } else if !saw_root {
                        document.root = index;
                        saw_root = true;
                    }
                }
                Ok(Event::End(_)) => {
                    stack.pop();
                }
                Ok(Event::Text(text)) => {
                    if let Some(current) = stack.last().copied() {
                        document.nodes[current]
                            .text
                            .push_str(&String::from_utf8_lossy(text.as_ref()));
                    }
                }
                Ok(Event::CData(text)) => {
                    if let Some(current) = stack.last().copied() {
                        document.nodes[current]
                            .text
                            .push_str(&String::from_utf8_lossy(text.as_ref()));
                    }
                }
                Ok(Event::Eof) => break,
                Ok(_) => {}
                Err(error) => {
                    return Err(format!(
                        "XML parse error at {}: {error}",
                        reader.buffer_position()
                    ))
                }
            }
        }
        if !saw_root {
            return Err("XML document has no root element".into());
        }
        Ok(document)
    }

    pub fn node(&self, index: usize) -> Option<&XmlNode> {
        self.nodes.get(index)
    }
}
