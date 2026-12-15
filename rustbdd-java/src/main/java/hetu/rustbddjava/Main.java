package hetu.rustbddjava;

import java.io.File;
import java.io.FileWriter;
import java.io.IOException;
import java.io.PrintWriter;
import java.util.ArrayList;
import java.util.List;

/**
 * Command-line entry point: encodes the data plane of one or more datasets into per-port
 * BDD predicates with the Java port of biodivine-lib-bdd. It only encodes; no reachability
 * is verified.
 */
public final class Main {
    private static final String USAGE = String.join("\n",
            "Usage: rustbdd-java --data-dir <DIR> [--dataset <NAME>[,<NAME>...]] [--threads <N>] [--output <DIR>]",
            "",
            "  --data-dir <DIR>   dataset directory, or the directory holding fattree/<name>/ or <name>/",
            "  --dataset <NAMES>  dataset name(s), comma separated, looked up as DIR/fattree/<name>",
            "                     then DIR/<name>; without it DIR itself is the dataset",
            "  --threads <N>      worker threads (default: all cores)",
            "  --output <DIR>     also write <DIR>/rustbdd-java.csv");

    private Main() {}

    public static void main(String[] args) throws Exception {
        String dataDir = null;
        String datasets = null;
        String output = null;
        int threads = Runtime.getRuntime().availableProcessors();
        for (int i = 0; i < args.length; i++) {
            String a = args[i];
            switch (a) {
                case "--data-dir" -> dataDir = value(args, ++i, a);
                case "--dataset" -> datasets = value(args, ++i, a);
                case "--threads" -> threads = Integer.parseInt(value(args, ++i, a));
                case "--output" -> output = value(args, ++i, a);
                case "-h", "--help" -> {
                    System.out.println(USAGE);
                    return;
                }
                default -> fail("unknown argument " + a);
            }
        }
        if (dataDir == null) fail("--data-dir is required");
        if (threads < 1) fail("--threads must be at least 1");

        List<String[]> specs = resolve(new File(dataDir), datasets);
        PrintWriter csv = null;
        if (output != null) {
            File dir = new File(output);
            if (!dir.isDirectory() && !dir.mkdirs()) fail("cannot create " + dir);
            csv = new PrintWriter(new FileWriter(new File(dir, "rustbdd-java.csv"), false));
            csv.println("dataset, devices, rules, ports");
        }
        for (String[] spec : specs) {
            Encoder.Result r = Encoder.encode(new File(spec[1]).toPath(), threads);
            System.out.println("Dataset: " + spec[0]);
            System.out.println("Devices: " + r.devices + ", Rules: " + r.rules + ", Ports: " + r.ports);
            if (csv != null) {
                csv.println(spec[0] + ", " + r.devices + ", " + r.rules + ", " + r.ports);
                csv.flush();
            }
        }
        if (csv != null) csv.close();
    }

    /** Returns {name, directory} pairs, using the same lookup rules as the Rust programs. */
    private static List<String[]> resolve(File dataDir, String datasets) throws IOException {
        List<String[]> out = new ArrayList<>();
        if (datasets == null) {
            out.add(new String[]{check(dataDir.getCanonicalFile().getName(), dataDir), dataDir.getPath()});
            return out;
        }
        for (String raw : datasets.split(",")) {
            String name = raw.trim();
            if (name.isEmpty()) continue;
            File first = new File(new File(dataDir, "fattree"), name);
            File second = new File(dataDir, name);
            File dir = new File(second, "routes").isDirectory() && !new File(first, "routes").isDirectory()
                    ? second : first;
            out.add(new String[]{check(name, dir), dir.getPath()});
        }
        if (out.isEmpty()) fail("no dataset given");
        return out;
    }

    private static String check(String name, File dir) {
        for (String f : new String[]{"topology.json", "packet_space.json", "edge_devices", "routes"}) {
            if (!new File(dir, f).exists()) fail("dataset " + name + ": missing " + new File(dir, f));
        }
        return name;
    }

    private static String value(String[] args, int i, String flag) {
        if (i >= args.length) fail(flag + " needs a value");
        return args[i];
    }

    private static void fail(String msg) {
        System.err.println("error: " + msg);
        System.err.println(USAGE);
        System.exit(2);
    }
}
