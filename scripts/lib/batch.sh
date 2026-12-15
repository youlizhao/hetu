# Shared setup for run_all_*.sh. Each caller sets MODE and DEFAULT_PROGRAMS.
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT="${OUTPUT_DIR:-${ROOT}/results}/${MODE}"
DATA_DIR="${DATA_DIR:-${ROOT}/datasets}"
read -ra programs <<< "${PROGRAMS:-$DEFAULT_PROGRAMS}"
for prog in "${programs[@]}"; do
  if [[ " $DEFAULT_PROGRAMS " != *" $prog "* ]]; then
    echo "Unsupported $MODE program: $prog" >&2; exit 1
  fi
done

datasets=()
if [[ -n ${DATASETS:-} ]]; then
  IFS=, read -ra datasets <<< "$DATASETS"
else
  IFS=, read -ra sizes <<< "${K_LIST:-4}"
  for k in "${sizes[@]}"; do
    [[ $k =~ ^[0-9]+$ ]] || { echo "Invalid FatTree size: $k" >&2; exit 1; }
    datasets+=("fattree$k")
  done
fi
for name in "${datasets[@]}"; do
  case "$name" in ''|.|..|*/*) echo "Invalid dataset name: $name" >&2; exit 1 ;; esac
done

if [[ " ${programs[*]} " == *' rustbdd-java '* ]]; then
  mvn -q -f "$ROOT/rustbdd-java/pom.xml" package
  read -ra java_opts <<< "${JAVA_OPTS:--Xmx64g}"
fi
if [[ " ${programs[*]} " == *' tobdd '* ]]; then
  "$ROOT/scripts/setup_tobdd.sh"
fi
for prog in "${programs[@]}"; do
  if [[ $prog != rustbdd-java && $prog != tobdd ]]; then
    "$ROOT/scripts/setup_bdd.sh"
    cargo build --release --manifest-path "$ROOT/Cargo.toml"
    break
  fi
done

run_batch() {
  local name prog dir gate
  local -a args
  for name in "${datasets[@]}"; do
    dir="$OUT/$name"
    mkdir -p "$dir"
    args=(--data-dir "$DATA_DIR" --dataset "$name" --output "$dir")
    if [[ -n ${THREADS:-} ]]; then args+=(--threads "$THREADS"); fi
    gate=0
    if [[ $name =~ ^fattree[0-9]+$ ]]; then gate=1; fi
    for prog in "${programs[@]}"; do
      echo "=== $MODE: $name / $prog"
      if [[ $prog == rustbdd-java ]]; then
        "${JAVA_HOME:+${JAVA_HOME}/bin/}java" "${java_opts[@]}" -jar "$ROOT/rustbdd-java/target/rustbdd-java.jar" "${args[@]}"
      elif [[ $prog == tobdd ]]; then
        "$ROOT/tobdd-cpp/build/tobdd-encoder" "${args[@]}"
      elif [[ $prog == pdfs || $prog == pbfs ]]; then
        "$ROOT/target/release/$prog" "${args[@]}" --time-limit "${TIME_LIMIT:-7200}"
      elif [[ ${FATTREE_GATE:-$gate} == 1 && ( $prog == hetu || $prog == hetu-wo-npnet ) ]]; then
        HETU_GATE_FORCE=L1_COMPLETE_RULE=off,L2_MERGE_PORT_SPACE=off,L3_AND=off,L3_NOT=off \
          "$ROOT/target/release/$prog" "${args[@]}" "$@"
      else
        "$ROOT/target/release/$prog" "${args[@]}" "$@"
      fi
    done
    echo "Results in $dir"
  done
}
