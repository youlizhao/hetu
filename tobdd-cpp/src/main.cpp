// TOBDD encoder: the plain FIB encoding of rustbdd-java (and hetu-wo-npbdd) on TOBDD
// (github.com/guodong/tobdd, library name nanobdd).
//
// For every device, rules are taken longest prefix first. Each rule claims the headers no
// earlier rule took (hit = prefix AND NOT used, used |= hit), and every output port that is
// in topology.json collects the hits of its rules (port |= hit). Rules outside the
// destination space are skipped as in rustbdd-java: a non-default rule whose prefix text
// does not start with the common textual prefix of all packet_space.json prefixes, and any
// rule disjoint from the union of the edge devices' prefixes (one, the last, per device).
//
// Devices are encoded in parallel; each worker reads a device's route file right before
// encoding it.

#include <nanobdd/nanobdd.h>
#include <nlohmann/json.hpp>

#include <arpa/inet.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <dirent.h>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <map>
#include <mutex>
#include <set>
#include <sstream>
#include <stdexcept>
#include <string>
#include <sys/stat.h>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <vector>

namespace {

constexpr uint32_t kVars = 128;

struct Rule {
  std::string prefix;
  uint32_t prefix_len = 0;
  std::vector<std::string> ports;
};

struct Packet {
  std::string prefix;
  uint32_t prefix_len = 0;
  std::string host;
};

bool is_dir(const std::string& p) {
  struct stat st;
  return stat(p.c_str(), &st) == 0 && S_ISDIR(st.st_mode);
}

nlohmann::json read_json(const std::string& path) {
  std::ifstream in(path);
  if (!in) throw std::runtime_error("cannot read " + path);
  std::stringstream buf;
  buf << in.rdbuf();
  return nlohmann::json::parse(buf.str());
}

/// Field lookup honoring the aliases of the input format.
const nlohmann::json* field(const nlohmann::json& o, const char* name, const char* alias) {
  auto it = o.find(name);
  if (it == o.end() && alias) it = o.find(alias);
  return it == o.end() ? nullptr : &*it;
}

const nlohmann::json& require(const nlohmann::json& o, const char* name, const char* alias) {
  if (const auto* v = field(o, name, alias)) return *v;
  throw std::runtime_error(std::string("missing field ") + name);
}

std::vector<std::string> list_files(const std::string& dir) {
  std::vector<std::string> out;
  DIR* d = opendir(dir.c_str());
  if (!d) throw std::runtime_error("cannot open " + dir);
  while (dirent* e = readdir(d)) {
    std::string name = e->d_name;
    if (name.empty() || name[0] == '.') continue;  // ., .., and hidden files such as .DS_Store
    struct stat st;
    if (stat((dir + "/" + name).c_str(), &st) == 0 && S_ISREG(st.st_mode)) out.push_back(name);
  }
  closedir(d);
  std::sort(out.begin(), out.end());
  return out;
}

std::vector<bool> ip_bits(const std::string& ip) {
  unsigned char bytes[16];
  size_t len = 0;
  if (inet_pton(AF_INET, ip.c_str(), bytes) == 1) {
    len = 4;
  } else if (inet_pton(AF_INET6, ip.c_str(), bytes) == 1) {
    len = 16;
  } else {
    throw std::runtime_error("invalid ip " + ip);
  }
  std::vector<bool> bits;
  for (size_t b = 0; b < len; ++b)
    for (int i = 7; i >= 0; --i) bits.push_back((bytes[b] >> i) & 1);
  return bits;
}

/// Prefix as a conjunction over its first prefix_len address bits. Bit 0 of the address maps
/// to variable kVars-1, bit 1 to kVars-2, and so on (as in HeTu and rustbdd-java).
nanobdd::Bdd encode_prefix(const std::string& ip, uint32_t prefix_len) {
  nanobdd::Bdd out = nanobdd::bddTrue();
  if (prefix_len == 0) return out;
  auto bits = ip_bits(ip);
  uint32_t n = std::min<uint32_t>(prefix_len, std::min<uint32_t>(kVars, bits.size()));
  for (uint32_t i = 0; i < n; ++i) {
    uint32_t var = kVars - 1 - i;
    out &= bits[i] ? nanobdd::getVar(var) : nanobdd::getNvar(var);
  }
  return out;
}

std::vector<Packet> load_packets(const std::string& path) {
  std::vector<Packet> out;
  auto root = read_json(path);
  auto add = [&](const nlohmann::json& o, const std::string* host) {
    Packet p;
    p.prefix = require(o, "prefix", "ip").get<std::string>();
    p.prefix_len = require(o, "prefix_len", nullptr).get<uint32_t>();
    p.host = host ? *host : require(o, "host_name", nullptr).get<std::string>();
    out.push_back(std::move(p));
  };
  if (root.is_array()) {
    for (const auto& o : root) add(o, nullptr);
  } else {
    for (const auto& [host, list] : root.items())
      if (list.is_array())
        for (const auto& o : list) add(o, &host);
  }
  return out;
}

std::vector<Rule> load_rules(const std::string& path) {
  std::vector<Rule> rules;
  for (const auto& o : read_json(path)) {
    Rule r;
    r.prefix = require(o, "prefix", "ip").get<std::string>();
    r.prefix_len = require(o, "prefix_len", nullptr).get<uint32_t>();
    if (auto* ports = field(o, "nexthop_infs", "ports"))
      for (const auto& p : *ports) r.ports.push_back(p.get<std::string>());
    rules.push_back(std::move(r));
  }
  // Longest prefix first; ties by prefix text, keeping file order otherwise (as HeTu).
  std::stable_sort(rules.begin(), rules.end(), [](const Rule& a, const Rule& b) {
    if (a.prefix_len != b.prefix_len) return a.prefix_len > b.prefix_len;
    return a.prefix < b.prefix;
  });
  return rules;
}

std::string common_prefix(const std::vector<Packet>& packets) {
  if (packets.empty()) return "";
  std::string c = packets[0].prefix;
  for (const auto& p : packets) {
    size_t j = 0;
    while (j < c.size() && j < p.prefix.size() && c[j] == p.prefix[j]) ++j;
    c.resize(j);
  }
  return c;
}

struct Args {
  std::string data_dir;
  std::string dataset;
  std::string output = "results";
  unsigned threads = std::max(1u, std::thread::hardware_concurrency());
};

Args parse_args(int argc, char** argv) {
  Args a;
  if (const char* v = std::getenv("DATA_DIR")) a.data_dir = v;
  if (const char* v = std::getenv("OUTPUT_DIR")) a.output = v;
  if (const char* v = std::getenv("RAYON_NUM_THREADS")) a.threads = std::max(1, std::atoi(v));
  for (int i = 1; i < argc; ++i) {
    std::string k = argv[i];
    auto value = [&]() -> std::string {
      if (i + 1 >= argc) throw std::runtime_error("missing value for " + k);
      return argv[++i];
    };
    if (k == "--data-dir") a.data_dir = value();
    else if (k == "--dataset") a.dataset = value();
    else if (k == "--output") a.output = value();
    else if (k == "--threads") a.threads = std::max(1, std::atoi(value().c_str()));
    else if (k == "--help" || k == "-h") {
      std::printf(
          "usage: tobdd-encoder --data-dir DIR [--dataset NAME] [--threads N] [--output DIR]\n");
      std::exit(0);
    } else {
      throw std::runtime_error("unknown option " + k);
    }
  }
  if (a.data_dir.empty()) throw std::runtime_error("--data-dir is required");
  return a;
}

}  // namespace

int main(int argc, char** argv) {
  try {
    Args args = parse_args(argc, argv);
    std::string base = args.data_dir;
    while (base.size() > 1 && base.back() == '/') base.pop_back();
    std::string name = args.dataset;
    if (!name.empty()) {
      base = is_dir(args.data_dir + "/fattree/" + name + "/routes")
                 ? args.data_dir + "/fattree/" + name
                 : args.data_dir + "/" + name;
    } else {
      name = base.substr(base.find_last_of('/') + 1);
    }
    if (!is_dir(base + "/routes")) throw std::runtime_error(base + " has no routes/ directory");
    std::printf("Dataset: %s\n", name.c_str());

    // Devices: every node in the topology, every route file, every packet_space host.
    std::map<std::string, std::unordered_set<std::string>> topo_ports;
    for (const auto& l : read_json(base + "/topology.json")) {
      topo_ports[l["src_node"].get<std::string>()].insert(l["src_port"].get<std::string>());
      topo_ports[l["dst_node"].get<std::string>()].insert(l["dst_port"].get<std::string>());
    }
    std::set<std::string> devices;
    for (const auto& [d, _] : topo_ports) devices.insert(d);
    auto route_files = list_files(base + "/routes");
    for (const auto& f : route_files) devices.insert(f);
    auto packets = load_packets(base + "/packet_space.json");
    for (const auto& p : packets) devices.insert(p.host);
    std::unordered_set<std::string> edge;
    {
      std::ifstream in(base + "/edge_devices");
      if (!in) throw std::runtime_error("cannot read " + base + "/edge_devices");
      std::string line;
      while (std::getline(in, line)) {
        line.erase(0, line.find_first_not_of(" \t\r"));
        line.erase(line.find_last_not_of(" \t\r") + 1);
        if (!line.empty()) edge.insert(line);
      }
    }
    const std::string common = common_prefix(packets);

    const char* t = std::getenv("TOBDD_TABLE_SIZE");
    const char* c = std::getenv("TOBDD_CACHE_SIZE");
    nanobdd::init(t ? std::strtoull(t, nullptr, 10) : (size_t(1) << 26),
                  c ? std::strtoull(c, nullptr, 10) : (size_t(1) << 24), kVars);

    auto start = std::chrono::steady_clock::now();
    // Union of all entries of the edge devices' prefixes (as HeTu and rustbdd-java).
    nanobdd::Bdd all_space = nanobdd::bddFalse();
    for (const auto& p : packets)
      if (edge.count(p.host)) all_space |= encode_prefix(p.prefix, p.prefix_len);

    std::atomic<size_t> next{0}, rule_sum{0}, port_sum{0};
    std::exception_ptr failure;
    std::mutex failure_mutex;
    auto worker = [&]() {
      static const std::unordered_set<std::string> no_ports;
      try {
        for (size_t i; (i = next.fetch_add(1)) < route_files.size();) {
          const std::string& dev = route_files[i];
          auto it = topo_ports.find(dev);
          const auto& ports_in_topo = it == topo_ports.end() ? no_ports : it->second;
          auto rules = load_rules(base + "/routes/" + dev);
          size_t dev_rules = 0;
          for (const auto& r : rules) dev_rules += std::max<size_t>(1, r.ports.size());
          rule_sum += dev_rules;
          nanobdd::Bdd used = nanobdd::bddFalse();
          std::unordered_map<std::string, nanobdd::Bdd> port_bdds;
          for (const auto& r : rules) {
            if (!common.empty() && r.prefix_len != 0 && r.prefix.rfind(common, 0) != 0) continue;
            nanobdd::Bdd prefix = encode_prefix(r.prefix, r.prefix_len);
            if ((all_space & prefix).isFalse()) continue;
            nanobdd::Bdd hit = prefix - used;
            if (hit.isFalse()) continue;
            used |= hit;
            for (const auto& p : r.ports) {
              if (!ports_in_topo.count(p)) continue;
              auto [pit, inserted] = port_bdds.try_emplace(p, hit);
              if (!inserted) pit->second |= hit;
            }
          }
          port_sum += port_bdds.size();
        }
      } catch (...) {
        std::lock_guard<std::mutex> lock(failure_mutex);
        if (!failure) failure = std::current_exception();
        next = route_files.size();  // stop the other workers
      }
    };
    std::vector<std::thread> pool;
    unsigned n = std::min<size_t>(args.threads, std::max<size_t>(1, route_files.size()));
    for (unsigned k = 0; k < n; ++k) pool.emplace_back(worker);
    for (auto& th : pool) th.join();
    if (failure) std::rethrow_exception(failure);
    double secs =
        std::chrono::duration<double>(std::chrono::steady_clock::now() - start).count();

    std::printf("Devices: %zu, Rules: %zu, Ports: %zu\n", devices.size(), rule_sum.load(),
                port_sum.load());
    std::printf("Encoding: %.3f s (threads=%u)\n", secs, n);

    std::filesystem::create_directories(args.output);
    std::string out = args.output + "/tobdd.csv";
    bool fresh = !std::ifstream(out).good();
    std::ofstream csv(out, std::ios::app);
    if (!csv) throw std::runtime_error("cannot write " + out);
    if (fresh) csv << "dataset, devices, rules, ports\n";
    csv << name << ", " << devices.size() << ", " << rule_sum.load() << ", " << port_sum.load()
        << "\n";
    return 0;
  } catch (const std::exception& e) {
    std::fprintf(stderr, "error: %s\n", e.what());
    return 1;
  }
}
