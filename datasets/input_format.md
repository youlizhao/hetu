# Input data format

A dataset is a directory with four entries:

```text
<dataset>/
├── topology.json       # links
├── edge_devices        # devices whose pairwise reachability is checked
├── packet_space.json   # destination prefixes owned by devices
└── routes/             # one FIB file per device (file name = device name)
```

The programs take the dataset directory itself (`--data-dir <dataset>`) or a parent
directory plus a name (`--data-dir <parent> --dataset <name>`, looked up as
`<parent>/fattree/<name>` and then `<parent>/<name>`). The sample in
`datasets/fattree4/` follows this layout.

## `topology.json`

A JSON array of links. Each link connects a port of one device to a port of another and is
used in both directions:

```json
{
  "src_node": "aggri0i0",
  "src_port": "aggri0i0->corei0",
  "dst_node": "corei0",
  "dst_port": "corei0->aggri0i0"
}
```

Port names only have to be unique per device; the sample uses `<device>-><peer>`.

## `edge_devices`

Plain text, one device name per line, without blank lines; every edge device needs a file in
`routes/`. Reachability is checked for every ordered pair of edge devices (n·(n−1) pairs
when all n edge devices have an entry in `packet_space.json`). An edge device without an
entry in `packet_space.json` is a source only.

## `packet_space.json`

The destination prefixes. Two forms are accepted:

- a list of entries (used by FatTree and DCN):

  ```json
  [
    { "prefix": "10.0.0.0", "prefix_len": 24, "host_name": "edgei0i0" }
  ]
  ```

- an object mapping a device to its prefixes:

  ```json
  { "edgei0i0": [ { "prefix": "10.0.0.0", "prefix_len": 24 } ] }
  ```

Only the entries of edge devices are destinations. All programs (`hetu`, `toponet-rust`,
`rustbdd-java`, and `tobdd-encoder`) take the union of all entries belonging to each edge
device.

For reachability, HeTu, `rustbdd-java`, and `tobdd-encoder` skip FIB rules that cannot
match a destination: a rule whose prefix text does not start with the longest common textual
prefix of all listed prefixes (default routes, prefix length 0, are always kept), and a rule
disjoint from the union of the edge devices' prefixes. Detection (`--detect 1`) encodes
every rule.

## `routes/<device>`

A JSON array of FIB rules:

```json
[
  { "action": "ANY", "prefix": "10.0.1.0", "prefix_len": 24, "nexthop_infs": ["edgei0i0->aggri0i0"] }
]
```

| Field | Alias | Meaning |
| --- | --- | --- |
| `action` | `forward_type` | Forwarding type. HeTu treats `NULL` (any case) as an explicit discard; any other value forwards. `toponet-rust` and the BDD-library encoders ignore it. |
| `prefix` | `ip` | Destination prefix (IPv4 or IPv6 text form) |
| `prefix_len` | – | Prefix length |
| `nexthop_infs` | `ports` | Output ports; ports that are not in `topology.json` are ignored, except that a rule whose ports are all `<device>-><device>` delivers locally in HeTu |

Rules are matched longest prefix first (ties by prefix text); a rule only forwards the part
of its prefix not matched by longer prefixes. `rustbdd-java` takes the rules in file order
instead. The rule count used to size the caches is the
number of `"prefix_len"` keys in the route files, so a file must use that exact key.

