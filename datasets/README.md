# Datasets

This repository includes only [FatTree4 (FT4)](fattree4/). See [Input data format](input_format.md)
for the directory layout, file formats, and examples.

## FatTree

The paper uses datasets named `fattree<k>` (k-ary FatTree with ECMP). The `edge_devices`
file lists the edge (ToR) switches, and only their entries in `packet_space.json` are used
as destinations. In the bundled `fattree4`, every ToR switch (`Node0`–`Node7`) owns one
`/31` prefix.

The larger FatTree datasets are omitted due to space constraints. For instructions
on generating them, see [sNetVeri repository](https://github.com/sngroup-xmu/sNetVeri/blob/main/FattreeGen/README.md).

## DCN

The production network data for `DCN` are available on request. The dataset follows
the same directory layout as FatTree. It uses opaque device names, the list form of
`packet_space.json`, and the FIB rule fields `action`, `prefix`, `prefix_len`, and
`nexthop_infs`.
