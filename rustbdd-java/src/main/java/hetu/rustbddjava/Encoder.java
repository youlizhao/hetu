package hetu.rustbddjava;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.google.gson.stream.JsonReader;
import com.google.gson.stream.JsonToken;
import cz.muni.fi.biodivine.libbdd.Bdd;
import cz.muni.fi.biodivine.libbdd.BddPartialValuation;
import cz.muni.fi.biodivine.libbdd.BddVariable;
import cz.muni.fi.biodivine.libbdd.BddVariableSet;
import cz.muni.fi.biodivine.libbdd.BddVariableSetBuilder;

import java.io.BufferedReader;
import java.io.File;
import java.io.FileReader;
import java.io.Reader;
import java.net.InetAddress;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Encodes every device's forwarding rules into per-port BDD predicates (longest-prefix-match
 * semantics: each rule only claims the headers not taken by an earlier rule). Devices are
 * encoded in parallel, and each worker reads a device's route file right before encoding it,
 * so only the rules of the devices in flight are held in memory.
 */
public final class Encoder {
    static final int NVARS = 128;

    static final class Rule {
        String prefix;
        int prefixLen;
        List<String> ports = new ArrayList<>();
    }

    static final class Packet {
        String prefix;
        int prefixLen;
        String hostName;
    }

    static final class Device {
        String name;
        List<Rule> rules = new ArrayList<>();
        Set<String> topoPorts = new HashSet<>();
    }

    /** Counts reported for one dataset. */
    public static final class Result {
        public int devices;
        public long rules;
        public int ports;
    }

    private Encoder() {}

    public static Result encode(Path base, int nthreads) throws Exception {
        Map<String, Device> devices = new HashMap<>();
        loadTopology(base.resolve("topology.json"), devices);
        Map<Device, File> routeFiles = new HashMap<>();
        File[] files = base.resolve("routes").toFile().listFiles();
        if (files != null) {
            for (File f : files) {
                if (f.isFile()) routeFiles.put(device(devices, f.getName()), f);
            }
        }
        List<Packet> packets = loadPackets(base.resolve("packet_space.json"));
        Set<String> edgeHosts = loadEdgeDevices(base.resolve("edge_devices"));
        List<Packet> edgePackets = edgeHostPackets(packets, edgeHosts);
        List<String> dstPrefixes = new ArrayList<>();
        for (Packet p : packets) {
            dstPrefixes.add(p.prefix);
            device(devices, p.hostName);
        }
        String common = commonPrefix(dstPrefixes);
        Result out = new Result();
        out.devices = devices.size();

        BddVariableSetBuilder builder = BddVariableSetBuilder.create();
        BddVariable[] vars = new BddVariable[NVARS];
        for (int i = 0; i < NVARS; ++i) {
            vars[i] = builder.makeVariable("x" + (i + 1));
        }
        BddVariableSet vs = builder.build();
        Bdd zero = vs.mkFalse();

        Bdd allSpace = buildAllSpace(vs, vars, edgePackets, nthreads);

        List<Device> work = new ArrayList<>();
        for (Device d : devices.values()) {
            if (routeFiles.containsKey(d)) work.add(d);
        }
        if (work.isEmpty()) return out;
        int workers = Math.min(nthreads, work.size());

        AtomicInteger next = new AtomicInteger(0);
        AtomicInteger portSum = new AtomicInteger(0);
        AtomicLong ruleSum = new AtomicLong(0);
        runWorkers(workers, () -> {
            while (true) {
                int i = next.getAndIncrement();
                if (i >= work.size()) break;
                Device dev = work.get(i);
                try {
                    loadRouteFile(routeFiles.get(dev), dev);
                } catch (Exception e) {
                    throw new RuntimeException(e);
                }
                long[] pc = encodeDevice(vs, vars, zero, allSpace, dev, common);
                dev.rules = new ArrayList<>();
                portSum.addAndGet((int) pc[0]);
                ruleSum.addAndGet(pc[1]);
            }
        });

        out.rules = ruleSum.get();
        out.ports = portSum.get();
        return out;
    }

    /** Returns {number of ports with a predicate, number of rules (counting each ECMP next hop)}. */
    private static long[] encodeDevice(
            BddVariableSet vs, BddVariable[] vars, Bdd zero, Bdd allSpace, Device device, String common) {
        if (device.rules.isEmpty()) return new long[]{0, 0};
        Bdd used = zero;
        Map<String, Bdd> portBdds = new HashMap<>();
        long rules = 0;
        for (Rule rule : device.rules) {
            rules += Math.max(1, rule.ports.size());
            if (common.length() > 0 && rule.prefixLen != 0 && !rule.prefix.startsWith(common)) {
                continue;
            }
            Bdd prefix = encodePrefix(vs, vars, rule.prefix, rule.prefixLen);
            if (allSpace.and(prefix).isFalse()) continue;
            Bdd hit = prefix.and(used.not());
            if (hit.isFalse()) continue;
            used = used.or(hit);
            for (String port : rule.ports) {
                if (!device.topoPorts.contains(port)) continue;
                Bdd old = portBdds.get(port);
                portBdds.put(port, (old == null ? zero : old).or(hit));
            }
        }
        return new long[]{portBdds.size(), rules};
    }

    /** OR of all edge-host prefixes, reduced pairwise in parallel. */
    private static Bdd buildAllSpace(
            BddVariableSet vs, BddVariable[] vars, List<Packet> packets, int nthreads) throws Exception {
        List<Bdd> parts = new ArrayList<>(packets.size());
        for (Packet p : packets) {
            Bdd pref = encodePrefix(vs, vars, p.prefix, p.prefixLen);
            if (!pref.isFalse()) parts.add(pref);
        }
        while (parts.size() > 1) {
            int pairs = (parts.size() + 1) / 2;
            List<Bdd> src = parts;
            Bdd[] next = new Bdd[pairs];
            AtomicInteger job = new AtomicInteger(0);
            runWorkers(Math.min(nthreads, pairs), () -> {
                while (true) {
                    int p = job.getAndIncrement();
                    if (p >= pairs) break;
                    int a = p * 2;
                    next[p] = a + 1 >= src.size() ? src.get(a) : src.get(a).or(src.get(a + 1));
                }
            });
            parts = new ArrayList<>(List.of(next));
        }
        return parts.isEmpty() ? vs.mkFalse() : parts.get(0);
    }

    private static void runWorkers(int workers, Runnable task) throws Exception {
        ExecutorService pool = Executors.newFixedThreadPool(workers);
        List<Future<?>> futures = new ArrayList<>();
        for (int t = 0; t < workers; t++) futures.add(pool.submit(task));
        pool.shutdown();
        try {
            pool.awaitTermination(Long.MAX_VALUE, TimeUnit.DAYS);
            for (Future<?> f : futures) f.get();
        } catch (Exception e) {
            pool.shutdownNow();
            throw e;
        }
    }

    /**
     * Prefix as a conjunctive clause over the first {@code prefixLen} address bits.
     * Bit 0 of the address maps to variable NVARS-1, bit 1 to NVARS-2, and so on.
     */
    private static Bdd encodePrefix(BddVariableSet vs, BddVariable[] vars, String ip, int prefixLen) {
        if (prefixLen == 0) return vs.mkTrue();
        boolean[] bits = parseIpBits(ip);
        int effective = Math.min(prefixLen, Math.min(NVARS, bits.length));
        List<BddPartialValuation.VarValue> values = new ArrayList<>(effective);
        for (int i = 0; i < effective; ++i) {
            values.add(new BddPartialValuation.VarValue(vars[NVARS - 1 - i], bits[i]));
        }
        return vs.mkConjunctiveClause(BddPartialValuation.fromValues(values));
    }

    private static boolean[] parseIpBits(String ip) {
        try {
            byte[] bytes = InetAddress.getByName(ip).getAddress();
            boolean[] bits = new boolean[bytes.length * 8];
            int p = 0;
            for (byte value : bytes) {
                for (int i = 7; i >= 0; i--) {
                    bits[p++] = ((value & 0xff) & (1 << i)) != 0;
                }
            }
            return bits;
        } catch (Exception e) {
            throw new RuntimeException("invalid ip " + ip, e);
        }
    }

    private static Device device(Map<String, Device> devices, String name) {
        return devices.computeIfAbsent(name, n -> {
            Device d = new Device();
            d.name = n;
            return d;
        });
    }

    private static String commonPrefix(List<String> prefixes) {
        if (prefixes.isEmpty()) return "";
        String common = prefixes.get(0);
        for (int i = 1; i < prefixes.size(); i++) {
            String p = prefixes.get(i);
            int j = 0;
            while (j < common.length() && j < p.length() && common.charAt(j) == p.charAt(j)) j++;
            common = common.substring(0, j);
            if (common.isEmpty()) break;
        }
        return common;
    }

    private static void loadTopology(Path path, Map<String, Device> devices) throws Exception {
        JsonArray arr;
        try (Reader r = new FileReader(path.toFile())) {
            arr = JsonParser.parseReader(r).getAsJsonArray();
        }
        for (JsonElement e : arr) {
            JsonObject o = e.getAsJsonObject();
            device(devices, o.get("src_node").getAsString()).topoPorts.add(o.get("src_port").getAsString());
            device(devices, o.get("dst_node").getAsString()).topoPorts.add(o.get("dst_port").getAsString());
        }
    }

    /** Streams one route file (a JSON array of rules) into {@code dev.rules}. */
    private static void loadRouteFile(File f, Device dev) throws Exception {
        try (JsonReader reader = new JsonReader(new FileReader(f))) {
            if (reader.peek() != JsonToken.BEGIN_ARRAY) return;
            reader.beginArray();
            while (reader.hasNext()) {
                reader.beginObject();
                Rule r = new Rule();
                while (reader.hasNext()) {
                    String name = reader.nextName();
                    if ("prefix".equals(name)) {
                        r.prefix = reader.nextString();
                    } else if ("prefix_len".equals(name)) {
                        r.prefixLen = reader.nextInt();
                    } else if ("nexthop_infs".equals(name) && reader.peek() == JsonToken.BEGIN_ARRAY) {
                        reader.beginArray();
                        while (reader.hasNext()) r.ports.add(reader.nextString());
                        reader.endArray();
                    } else {
                        reader.skipValue();
                    }
                }
                reader.endObject();
                dev.rules.add(r);
            }
            reader.endArray();
        }
    }

    private static Set<String> loadEdgeDevices(Path path) throws Exception {
        Set<String> names = new HashSet<>();
        try (BufferedReader br = new BufferedReader(new FileReader(path.toFile()))) {
            String line;
            while ((line = br.readLine()) != null) {
                line = line.trim();
                if (!line.isEmpty()) names.add(line);
            }
        }
        return names;
    }

    private static List<Packet> edgeHostPackets(List<Packet> packets, Set<String> edgeHosts) {
        List<Packet> out = new ArrayList<>();
        for (Packet p : packets) {
            if (p.hostName != null && edgeHosts.contains(p.hostName)) out.add(p);
        }
        return out;
    }

    private static List<Packet> loadPackets(Path path) throws Exception {
        List<Packet> packets = new ArrayList<>();
        JsonElement root;
        try (Reader r = new FileReader(path.toFile())) {
            root = JsonParser.parseReader(r);
        }
        if (root.isJsonArray()) {
            for (JsonElement e : root.getAsJsonArray()) {
                packets.add(packetFrom(e.getAsJsonObject(), null));
            }
        } else if (root.isJsonObject()) {
            for (Map.Entry<String, JsonElement> kv : root.getAsJsonObject().entrySet()) {
                if (!kv.getValue().isJsonArray()) continue;
                for (JsonElement e : kv.getValue().getAsJsonArray()) {
                    packets.add(packetFrom(e.getAsJsonObject(), kv.getKey()));
                }
            }
        }
        return packets;
    }

    private static Packet packetFrom(JsonObject o, String host) {
        Packet p = new Packet();
        p.hostName = host;
        if (o.has("host_name")) p.hostName = o.get("host_name").getAsString();
        if (o.has("prefix")) p.prefix = o.get("prefix").getAsString();
        p.prefixLen = o.get("prefix_len").getAsInt();
        return p;
    }
}
