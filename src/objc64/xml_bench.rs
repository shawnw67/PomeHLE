// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::{Mem64, NativeMethod, Objc64Runtime, XmlDocument, XmlObject};
use std::{fmt::Write, time::Instant};

// Isolate the native TouchXML methods from parsing, filesystem and selector
// lookup. Each walk starts with a new runtime and a cold NSString cache.
fn walk(nodes: usize) -> Result<u128, String> {
    use NativeMethod::{
        XmlAttributeForName, XmlChildAt, XmlChildCount, XmlName, XmlRoot, XmlStringValue,
    };

    let mut mem = Mem64::new_native();
    let mut rt = Objc64Runtime::new(&mut mem)?;
    rt.register_hle_class("NSObject", None)?;
    for class in ["NSString", "CXMLDocument", "CXMLElement", "CXMLNode"] {
        rt.register_hle_class(class, Some("NSObject"))?;
    }
    let mut source = String::from("<form>");
    let mut expected = Vec::with_capacity(nodes);
    for i in 0..nodes {
        let name = format!("view{}", i % 11);
        let id = format!("id{i}");
        let text = format!("label-{i}");
        write!(source, "<{name} id=\"{id}\">{text}</{name}>").unwrap();
        expected.push((name, id, text));
    }
    source.push_str("</form>");
    let cls = rt.class_address("CXMLDocument").unwrap();
    let document = rt.alloc_for_class(&mut mem, cls)?;
    rt.xml_documents
        .insert(document, XmlDocument::parse(&source)?);
    rt.xml_objects
        .insert(document, XmlObject::Document(document));
    let key = rt.alloc_string(&mut mem, "id")?;
    let mut call = |receiver, method, args: &[u64]| {
        let class = rt.object_get_class_address(&mem, receiver);
        rt.call_native(method, &mut mem, receiver, class, false, args)
    };
    let mut actual = Vec::with_capacity(nodes);
    let start = Instant::now();
    let root = call(document, XmlRoot, &[])?;
    assert_eq!(call(root, XmlChildCount, &[])?, nodes as u64);
    for i in 0..nodes {
        let child = call(root, XmlChildAt, &[i as u64])?;
        let attr = call(child, XmlAttributeForName, &[key])?;
        actual.push((
            call(child, XmlName, &[])?,
            call(attr, XmlName, &[])?,
            call(attr, XmlStringValue, &[])?,
            call(child, XmlStringValue, &[])?,
        ));
    }
    let ns = start.elapsed().as_nanos();
    assert_eq!(call(root, XmlChildAt, &[nodes as u64])?, 0);
    for ((name, key, id, text), (n, i, t)) in actual.into_iter().zip(expected) {
        for (object, wanted) in [(name, n.as_str()), (key, "id"), (id, &i), (text, &t)] {
            assert_eq!(
                rt.read_string_object(&mem, object)?.as_deref(),
                Some(wanted)
            );
        }
    }
    Ok(ns)
}

#[test]
fn xml_walk_preserves_child_order_names_attributes_and_text() {
    walk(17).unwrap();
}

#[test]
#[ignore = "TouchXML traversal microbenchmark"]
fn bench_xml_walk() {
    for nodes in [128, 1024] {
        let mut samples = [0; 5];
        for ns in &mut samples {
            *ns = walk(nodes).unwrap();
        }
        samples.sort_unstable();
        println!("XML walk nodes={nodes} median_ns={} samples_ns={samples:?} checked_strings_per_walk={}",samples[2],nodes*4);
    }
}
