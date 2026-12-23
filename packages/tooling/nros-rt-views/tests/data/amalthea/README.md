# AMALTHEA XMI schema (test data)

The `nros-rt-views` tests validate `nros rt export --format amalthea` output
against the AMALTHEA XMI schema with `xmllint`. Nothing here is compiled into
an image or shipped in the published crate (`Cargo.toml` excludes this
directory).

| File | Origin | License |
| --- | --- | --- |
| `amalthea-xmi.xsd` | Eclipse APP4MC 3.3.0, `xml-schema-xmi/amalthea-xmi.xsd` from the release's schema archive, unmodified (sha256 `c02151da80aaddeeacc13db96bb10cd4647f48c53484dfd4d44fac79150c99d1`) | EPL-2.0, Copyright (c) 2015-2024 Robert Bosch GmbH and others |
| `XMI.xsd` | written for nano-ros: the few OMG XMI attributes the schema imports | MIT OR Apache-2.0 |

The schema imports EMF's `platform:/plugin/org.eclipse.emf.ecore/model/XMI.xsd`,
which exists only inside Eclipse. The test copies the schema into a temporary
directory with that one `schemaLocation` pointed at `XMI.xsd`, and validates
against the copy, so the file kept here stays as upstream published it.

To update: take `amalthea-xmi.xsd` from the APP4MC release whose namespace
the export writes (`AMALTHEA_NS` in `src/amalthea.rs`), replace the file,
and update the version and sha256 above.
