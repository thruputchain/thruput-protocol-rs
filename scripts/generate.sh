#!/bin/bash

# XDR files in protocol/ from which to generate rust for thruput-xdr
protos=(
  types.x
  contract.x
  exec_result.x
  event.x
  genesis.x
  transaction.x
  invoke_flag.x
  invoke_args.x
  retrocausal_queue.x
  storage_cost.x
  network_config.x
  syscall_error.x
  auth_claim.x
  standard_asset_events.x
  address_auth.x
  storage_item.x
  precompiles.x
  auth_token.x
  preimage.x
  outbound_queue.x
  header.x
  validator.x
  network.x
)

traces=(
  db_conflict.x
  transaction_trace.x
  # view.x carries an InvocationFrameTrace, and thruput-trace depends on
  # thruput-xdr, so it is generated here rather than into thruput-xdr.
  view.x
)

# XDR files for thruput-trace's ffi_enums module
ffi_enums=(
  ffi_enums.x
)

scps=(
  scp.x
  scp_config.x
  scp_control.x
  scp_handle.x
)

rpcs=(
  test_rpc.x
)

# Node types shared by the node RPC crates
node_types=(
  consensus.x
  parallel.x
  proposal.x
  rpc_types.x
)

coordinators=(
  batch.x
  bristlecone.x
  catchup.x
  config.x
  discovery.x
  dogwood.x
  dogwood_kit.x
  genesis_prior.x
  integration.x
  loadgen.x
  multiplex.x
  repair.x
)

specs=(
  contract_spec.x
)


# Arguments: --check fails if the regenerated sources differ from the
# committed ones. --out DIR writes only the compiler's output, under DIR,
# leaving this checkout alone.
check=false
out=.
while [[ $# -gt 0 ]]; do
  case $1 in
    --check) check=true ;;
    --out) out=${2:?--out needs a directory}; shift ;;
    *) echo "usage: $0 [--check] [--out DIR]" >&2; exit 2 ;;
  esac
  shift
done

# Without XDRC, use the thruput-xdr-codegen pinned in xdrc.sh, as CI does.
# XDRC may name another build that takes the same options, such as a local
# one.
if [[ -z $XDRC ]]; then
  source "$(dirname "$0")/xdrc.sh"
  XDRC=$(xdrc_install)
fi

echo "-- Using XDRC=${XDRC} --" >&2

if [[ ! -x "${XDRC}" ]]; then
  echo "error: no compiler is executable at ${XDRC}; set XDRC" >&2
  exit 1
fi
if [[ $out == . ]] && ! python3 -c 'import yaml' >/dev/null 2>&1; then
  echo "error: PyYAML is required; install PyYAML==6.0.3 in the active Python environment" >&2
  exit 1
fi

set -ex

generate() {
  proto=${1:?}
  package=${2:?}
  name=$(basename "${proto}" .x)
  $XDRC --rust --rust-no-feature spec -o "${out}/${package}/src/${name}.rs" "${proto}"
}

generate_rpc() {
  proto=${1:?}
  package=${2:?}
  name=$(basename "${proto}" .x)
  $XDRC --rust --rust-feature xdrs --rust-feature schema --rust-no-feature spec -o "${out}/${package}/src/${name}.rs" "${proto}"
}

generate_trace() {
  proto=${1:?}
  package=${2:?}
  name=$(basename "${proto}" .x)
  $XDRC --rust --rust-feature xdrs --rust-no-feature spec -o "${out}/${package}/src/${name}.rs" "${proto}"
}

# thruput-spec is always no_std and has no `std` feature, so leave out what
# the compiler would otherwise gate on one.
generate_contract_spec() {
  proto=${1:?}
  package=${2:?}
  name=$(basename "${proto}" .x)
  $XDRC --rust --rust-feature xdrs --rust-no-feature spec --rust-no-feature std -o "${out}/${package}/src/${name}.rs" "${proto}"
}

for proto in "${protos[@]}"; do
  generate "protocol/${proto}" "thruput-xdr"
done

for trace in "${traces[@]}"; do
  generate_trace "protocol/${trace}" "thruput-trace"
done

# The compiler preserves this XDR fixed-opaque notation in rustdoc, where it is parsed
# as an intra-doc link and fails documentation builds with warnings denied.
perl -pi -e 's/ContractAddress\[32\]/`ContractAddress[32]`/' "${out}/thruput-trace/src/db_conflict.rs"

# transaction_trace switches unions on these codes, so they need the same
# unconditional XDR derives, and the same `schema`-gated schema derives, as the
# traces.
for ffi_enum in "${ffi_enums[@]}"; do
  generate_trace "protocol/${ffi_enum}" "thruput-trace"
done

for rpc in "${rpcs[@]}"; do
  generate_rpc "protocol/${rpc}" "thruput-rpc"
done

for scp in "${scps[@]}"; do
  generate_rpc "protocol/${scp}" "thruput-scp"
done

for node_type in "${node_types[@]}"; do
  generate_rpc "protocol/${node_type}" "thruput-node-types"
done

for coordinator in "${coordinators[@]}"; do
  generate_rpc "protocol/${coordinator}" "thruput-coordinator"
done

for spec in "${specs[@]}"; do
  generate_contract_spec "protocol/${spec}" "thruput-spec"
done

indexers=(
  indexer.x
  pagination.x
)

for idx in "${indexers[@]}"; do
  generate_rpc "protocol/${idx}" "thruput-indexer"
done

node_rpcs=(
  auth_card.x
  auth_rpc.x
  coord_sched.x
  db_sched.x
  event_rpc.x
  exec_sched.x
  sched_coord.x
  sched_db.x
  sched_event.x
  sched_exec.x
  sched_gateway.x
)

for node_rpc in "${node_rpcs[@]}"; do
  generate_rpc "protocol/${node_rpc}" "thruput-node-rpc"
done

db_gateways=(
  db_gateway.x
)

for dg in "${db_gateways[@]}"; do
  generate_rpc "protocol/${dg}" "thruput-db-gateway"
done

views=(
  view_gateway.x
)

for view in "${views[@]}"; do
  generate_rpc "protocol/${view}" "thruput-view"
done

operators=(
  operator.x
)

for op in "${operators[@]}"; do
  generate_rpc "protocol/${op}" "thruput-operator"
done

# A batch holds a block's transactions, up to hundreds of megabytes, so neither
# ParallelBatch nor a type that contains one is Clone: share one in an Arc, and
# encode it through xdrs::EncodesAs. A containing type missing here fails to compile.
no_clone=(
  thruput-node-types/src/parallel.rs:ParallelBatch
  thruput-node-types/src/parallel.rs:ParallelSignedTransactionBatch
  thruput-node-types/src/parallel.rs:ParallelSignedTransactionHashBatch
  thruput-node-types/src/parallel.rs:ParallelNondeterministicProposalDataBatch
  thruput-node-types/src/proposal.rs:ProposalTxs
  thruput-node-types/src/proposal.rs:Proposal
  thruput-node-types/src/consensus.rs:ConsensusBasis
  thruput-node-rpc/src/sched_coord.rs:SchedulerProposedBlock
  thruput-node-rpc/src/sched_coord.rs:SchedulerProposalResult
  thruput-node-rpc/src/sched_coord.rs:SchedulerValidationBlock
  thruput-node-rpc/src/sched_coord.rs:SchedulerValidationInput
  thruput-node-rpc/src/sched_coord.rs:SchedulerValidationResult
  thruput-coordinator/src/batch.rs:SubmittedTransactions
  thruput-coordinator/src/catchup.rs:CatchupBlock
  thruput-coordinator/src/catchup.rs:CatchupBlocksResult
  thruput-coordinator/src/catchup.rs:SignedCatchupBlocksResult
  thruput-coordinator/src/loadgen.rs:LoadgenExtension
  thruput-coordinator/src/loadgen.rs:LoadgenExtensionResult
  thruput-coordinator/src/multiplex.rs:MultiplexMessage
  thruput-coordinator/src/repair.rs:RepairedProposal
  thruput-coordinator/src/repair.rs:SignedRepairedProposal
  thruput-coordinator/src/repair.rs:RepairedBlocks
  thruput-coordinator/src/repair.rs:SignedRepairedBlocks
)

for entry in "${no_clone[@]}"; do
  TYPE=${entry#*:} perl -0777 -pi -e '
    s/(#\[derive\()Clone, ([^\n]*\n(?:#\[[^\n]*\n)*pub (?:struct|enum) $ENV{TYPE}\b)/$1$2/
      or die "no derived Clone to remove from $ENV{TYPE}\n"
  ' "${out}/${entry%%:*}"
done

if [[ $out != . ]]; then
  exit 0
fi

# Generate protocol version constant from the checked-out protocol submodule revision.
# ProtocolCommit is a fixed opaque[20], so the token must be exactly 20 bytes:
# the "hogp/" prefix leaves 15 for the commit id. Cut to width rather than
# using `rev-parse --short=15`, which treats 15 as a minimum and returns a
# longer prefix when one is needed for uniqueness.
PROTOCOL_HASH=$(git -C protocol rev-parse HEAD | cut -c1-15)
PROTOCOL_TOKEN="hogp/${PROTOCOL_HASH}"
if [[ ${#PROTOCOL_TOKEN} -ne 20 ]]; then
  echo "protocol token is ${#PROTOCOL_TOKEN} bytes, want 20: ${PROTOCOL_TOKEN}" >&2
  exit 1
fi
echo "-- Generating protocol version: ${PROTOCOL_TOKEN} --" >&2
cat > thruput-xdr/src/protocol_version.rs <<PEOF
// Generated by generate.sh — do not edit
use crate::network::ProtocolCommit;

/// The token identifying the protocol submodule revision, in the fixed-width
/// form the wire carries.
///
/// Typed as [ProtocolCommit] rather than a string: the bytes are printable
/// ASCII, but their width is part of the protocol, and the byte-string literal
/// below fails to compile if it no longer fills the array.
pub const PROTOCOL_VERSION: ProtocolCommit = *b"${PROTOCOL_TOKEN}";
PEOF

# Generate syscall documentation
echo "-- Generating syscall documentation --" >&2
python3 protocol/generate_syscalls_doc.py --json-output thruput-xdr/syscalls_docs.json
echo "-- Copying syscall.yaml to thruput-xdr/src/syscalls.yaml --" >&2
cp protocol/syscalls.yaml thruput-xdr/src/syscalls.yaml
echo "-- Generating syscall bindings --" >&2
cargo run --locked --quiet -p thruput-xdr-syscall-gen -- \
  thruput-xdr/src/syscalls.yaml thruput-xdr/syscalls_docs.json \
  thruput-xdr/src/syscalls/generated.rs \
  thruput-xdr/src/syscall_numbers.rs

if $check; then
  set +x
  generation_status=$(git status --porcelain --untracked-files=all)
  if [[ -n $generation_status ]]; then
    echo "Generated files are out of date:" >&2
    printf '%s\n' "$generation_status" >&2
    echo "Tracked diff summary:" >&2
    git diff --stat -- >&2
    exit 1
  fi
fi
