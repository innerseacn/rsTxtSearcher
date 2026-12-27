#!/usr/bin/env python3
"""Backend coverage for the manual checklist sections A-H, V-Y, AH-AN (#242).

    python3 scripts/suite/backend_coverage.py [--structure-only]
        [--data-dir PATH] [--real-home PATH] [--keep]

One command, one structured verdict: for every checkbox in the eighteen
sections this ticket owns, either an executable backend assertion or a typed
OPEN reason. The report is a per-item ledger, not a percentage.

What "asserted" means here
--------------------------
An item is backed by evidence that is observable *outside* the process:

  cargo test    a named Rust test in this repository. Six groups are actually
                EXECUTED by this command (incremental scan criteria, the two
                unindexed ledgers, the local-index service surface, the root
                gate config surface, the multi-library merge surface); their
                per-test ok status and the group exit code are recorded. The
                integration-target groups run exactly their claimed tests, so
                a flaky neighbour in the same file cannot redden this ledger.
  frontend      a named node:test case under frontend/test/. Its executor is
                the repository gate 'npm run test:csv'; this slice only proves
                the case still exists (that gate is run separately and its exit
                code is not claimed here).
  probe         a scenario this file runs: the synthetic multi-library
                benchmark and a malformed-config agent query against a freshly
                seeded temporary DataDir.
  wrapper       an existing test that an already-shipped cargo/npm gate runs.
                This command only proves the test still exists; it is NOT
                executed here and emits no red->green evidence from this run.
                Such an item has status 'wrapper' (never 'automated'), a typed
                'existing-test-wrapper' reason and a machine-readable
                evidence_kind='existing_test_wrapper' + wrapped_test=<name>.
                Every wrapper is listed in the report's 'wrappers' section,
                in both JSON and the --text rendering.

Everything else is an explicit OPEN: no assertion is invented, no UI, hover,
drag, tray, hotkey, clipboard, colour-contrast or native-OS behaviour is claimed
verified. Each partial/open item carries a typed reason and a one-line note
naming what a human still has to look at.

Honesty guards (all cheap, all fail the run)
--------------------------------------------
* the mapping and the checklist must agree item for item: a missing entry, a
  stale identity, a claim for an out-of-scope section (E/L belong to #244) or a
  status/reasonless entry fails the run;
* retired lines (struck through and marked 作废) must be claimed retired, and a
  live line may not be;
* every referenced cargo test must exist with '#[test] fn <name>' in the
  declared crate/target, and its platform tag must match the '#[cfg(...)]'
  attribute actually written above it;
* every referenced frontend case must exist as 'test("<title>"' in its file;
* every test this command executes must be claimed by at least one item, so an
  execution can never become evidence nobody points at.

The real DataDir is never touched: run.py's snapshot guard is reused (imported
read-only) around the whole run, and the probe DataDir is a private temporary
directory. Like the other suite slices this command needs python3, which the
Windows-native host does not ship: it is a WSL/dev-side gate, and the Windows
acceptance of every native item stays on its checklist line.

Exit codes: 0 pass, 1 guard/assertion/probe failure, 2 usage error.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys

# Windows defaults to cp1252 for stdio; scenario evidence carries Chinese text.
sys.stdout.reconfigure(encoding="utf-8", errors="replace")
sys.stderr.reconfigure(encoding="utf-8", errors="replace")
import tempfile
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Sequence

SCHEMA = "rstxt-suite/backend-coverage/v1"
ROOT = Path(__file__).resolve().parents[2]
CHECKLIST_PATH = ROOT / "docs" / "manual-test-checklist-archive.md"
IN_SCOPE = (
    "A",
    "B",
    "C",
    "D",
    "F",
    "G",
    "H",
    "V",
    "W",
    "X",
    "Y",
    "AH",
    "AI",
    "AJ",
    "AK",
    "AL",
    "AM",
    "AN",
)
# E (Windows first run) and L (installer) are #244's sections; this slice must
# never map, edit or claim them.
OWNED_ELSEWHERE = ("E", "L")

AUTOMATED = "automated"
PARTIAL = "partial"
WRAPPER = "wrapper"
OPEN = "open"
RETIRED = "retired"
POINTER = "pointer"
STATUSES = (AUTOMATED, PARTIAL, WRAPPER, OPEN, RETIRED, POINTER)

# Machine-readable evidence kinds carried by every item in the JSON report.
EXECUTED_HERE = "executed_here"
EXISTING_WRAPPER = "existing_test_wrapper"
PARTIAL_HERE = "partially_executed_here"
NO_EVIDENCE = "none"
EVIDENCE_KIND = {
    AUTOMATED: EXECUTED_HERE,
    PARTIAL: PARTIAL_HERE,
    WRAPPER: EXISTING_WRAPPER,
    OPEN: NO_EVIDENCE,
    RETIRED: NO_EVIDENCE,
    POINTER: NO_EVIDENCE,
}
WRAPPED_REASON = "existing-test-wrapper"
WRAPPED_GATE = "cargo test --offline --workspace（既有闸门，非本命令）"

REASONS: dict[str, str] = {
    "needs-real-window": "真实窗口交互（点击 / 输入 / 焦点 / 托盘 / 热键 / 布局）",
    "visual-only": "视觉或布局（滚动 / 粘性 / 配色 / 高亮落点 / 文案排版）",
    "hover-timing": "悬停意图与计时体感",
    "os-native": "Windows / macOS 原生能力（junction / 注册表 / 访达 / 系统权限）",
    "needs-real-corpus": "需真实语料 / 加密样本 / 真实数据目录（无头扫描入口不可用）",
    "human-judgement": "需人读报告或与文档基线对照",
    "deferred": "已暂缓，等条件满足后再排",
    WRAPPED_REASON: "现有测试包装，本命令不重跑（由既有 cargo/npm 闸门执行）",
}
WINDOW = "needs-real-window"
VISUAL = "visual-only"
HOVER = "hover-timing"
OS_NATIVE = "os-native"
CORPUS = "needs-real-corpus"
HUMAN = "human-judgement"
DEFERRED = "deferred"

CRATES = {
    "rstxt-core": "crates/core",
    "rstxt-service": "crates/service",
    "rstxt-parsers": "crates/parsers",
    "rstxt-agent": "crates/agent",
    "rstxt-app": "crates/app",
}

SECONDS = 900
BENCH_DOCS = 120
BENCH_LOCALS = "0,1,4"
BENCH_RUNS = 2
BENCH_HIT_WINDOW = 20

SECTION_NOTES = {
    "D": "注意事项节，没有 checkbox：无可断言对象，也没有待办语义（不计入未覆盖）。",
}


# ---------------------------------------------------------------------------
# Evidence references
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class TestRef:
    """A named Rust test; platform is the cfg attribute it must carry."""

    package: str
    target: str  # "lib" or an integration-test file stem under crates/<c>/tests
    name: str
    platform: str = "any"  # any | windows | unix


@dataclass(frozen=True)
class FrontendRef:
    file: str  # file stem under frontend/test
    name: str  # exact node:test title


@dataclass(frozen=True)
class ProbeRef:
    name: str  # key in PROBE_NAMES


def T(package: str, target: str, name: str, platform: str = "any") -> TestRef:
    return TestRef(package, target, name, platform)


def N(file: str, name: str) -> FrontendRef:
    return FrontendRef(file, name)


BENCH = ProbeRef("bench")
AGENT = ProbeRef("agent_degraded")
PROBE_NAMES = {"bench", "agent_degraded"}


@dataclass(frozen=True)
class Claim:
    status: str
    evidence: tuple[Any, ...] = ()
    reason: str | None = None
    note: str = ""
    # Set only on status == WRAPPER: the existing test group whose presence is
    # existence-checked here but whose assertions are run by a shipped gate.
    wrapped_test: str | None = None


RETIRED_CLAIM = Claim(RETIRED)


def auto(*evidence: Any, note: str = "") -> Claim:
    return Claim(AUTOMATED, evidence, None, note)


def part(reason: str, *evidence: Any, note: str = "") -> Claim:
    return Claim(PARTIAL, evidence, reason, note)


def wrap(wrapped_test: str, *evidence: Any, note: str) -> Claim:
    """Claim evidence that is already asserted by a shipped cargo/npm gate.

    status is deliberately not AUTOMATED: this command only regex-checks that
    the named tests still exist; it never executes or claims them this run.
    """
    return Claim(WRAPPER, evidence, WRAPPED_REASON, note, wrapped_test)


def opn(reason: str, note: str = "") -> Claim:
    return Claim(OPEN, (), reason, note)


def ptr(note: str) -> Claim:
    return Claim(POINTER, (), None, note)


# ---------------------------------------------------------------------------
# Shared test tuples (kept as names so an item table reads as claims, not noise)
# ---------------------------------------------------------------------------

SORT_ORDER = (T("rstxt-core", "sort_pushdown", "sort_default_order_is_score_primary_mtime_secondary"),)

HIGHLIGHT = (
    T("rstxt-core", "highlight_terms", "precise_exports_the_literal_atom_and_fuzzy_exports_grams"),
    T("rstxt-core", "highlight_terms", "highlight_terms_syntax_expression_excludes_operators_and_not"),
    T("rstxt-core", "highlight_terms", "highlight_terms_quoted_phrase_equals_the_bare_literal_in_precise"),
    T("rstxt-core", "highlight_terms", "highlight_terms_operator_only_query_returns_hits_without_terms"),
)

PREVIEW_DISK = (
    T("rstxt-core", "lib", "table_preview_windows_advance_by_offset_and_end_exactly_at_eof"),
    T("rstxt-core", "lib", "table_preview_windows_the_snapshot_with_the_shared_reason"),
    T("rstxt-core", "lib", "table_preview_non_utf8_csv_windows_the_decoded_snapshot"),
    T("rstxt-core", "lib", "table_preview_oversize_delimited_file_falls_back_to_the_snapshot"),
)

RELOCATE = (
    T("rstxt-service", "data_dir_relocation", "relocate_data_dir_pointer_current_slot_wins_over_previous"),
    T("rstxt-service", "data_dir_relocation", "relocate_data_dir_env_override_beats_pointer"),
    T("rstxt-service", "data_dir_relocation", "relocate_data_dir_unreachable_current_falls_back_to_previous_and_logs"),
    T("rstxt-service", "data_dir_relocation", "relocate_data_dir_restart_rebuilds_index_in_new_dir_and_keeps_old_dir"),
)

SYNTAX = (
    T("rstxt-core", "syntax_mode", "syntax_full_width_and_equivalent_to_ascii"),
    T("rstxt-core", "syntax_mode", "syntax_unterminated_quote_returns_stable_error_code"),
    T("rstxt-core", "syntax_mode", "syntax_regex_placeholder_guard_parses_regex_as_literal_term"),
    T("rstxt-core", "syntax_mode", "syntax_full_width_operators_search_end_to_end"),
)

PDF_STRESS = (
    T("rstxt-parsers", "lib", "stress_pdf_past_the_old_character_cap_keeps_its_tail"),
    T("rstxt-parsers", "lib", "stress_cjk_pdf_decodes_its_tail_without_mojibake"),
    T("rstxt-service", "pdf_stress", "stress_pdf_tails_are_searchable_and_a_broken_pdf_is_visible_as_a_failure"),
)

CSV_INDEX = (
    T("rstxt-service", "csv_tsv_indexing", "csv_tsv_xlsx_corpus_is_indexed_and_searchable"),
    T("rstxt-service", "csv_tsv_indexing", "gbk_csv_hit_text_is_readable_chinese_not_mojibake"),
    T("rstxt-service", "csv_tsv_indexing", "extensionless_file_is_not_indexed"),
    T("rstxt-service", "csv_tsv_indexing", "csv_body_text_survives_rescan_incrementally"),
    T("rstxt-parsers", "csv_tsv_extraction", "gbk_csv_decodes_to_chinese_without_mojibake"),
    T("rstxt-parsers", "csv_tsv_extraction", "csv_and_txt_share_one_decode_pipeline"),
)

SCAN_INCR = (
    T("rstxt-service", "scan", "second_scan_skips_unchanged"),
    T("rstxt-service", "scan", "modified_file_is_reindexed"),
    T("rstxt-service", "scan", "deleted_file_is_swept"),
    T("rstxt-service", "scan", "file_turned_binary_loses_index_entry_but_is_recorded_failed"),
    T("rstxt-service", "scan", "first_time_failure_is_recorded_and_not_retried_every_pass"),
    T("rstxt-service", "scan", "repaired_file_clears_its_failure_row"),
)

LEDGER = (
    T("rstxt-service", "unindexed_groups", "one_scan_fills_exactly_the_five_groups_and_keeps_the_ledgers_disjoint"),
    T("rstxt-service", "unindexed_groups", "a_rescan_that_changes_nothing_leaves_every_group_where_it_was"),
    T("rstxt-service", "coverage_report", "unsupported_formats_roll_up_per_extension_and_drill_down_to_the_same_files"),
    T("rstxt-service", "coverage_report", "an_encrypted_office_file_is_a_failure_row_in_its_own_group_not_a_coverage_row"),
    T("rstxt-service", "coverage_report", "a_file_that_stops_being_unsupported_leaves_the_coverage_ledger"),
    T("rstxt-service", "coverage_report", "a_rescan_that_changes_nothing_leaves_both_reports_alone"),
)

HIDDEN = (
    T("rstxt-service", "hidden_files", "skip_hidden_on_prunes_hidden_directories_from_hits_and_registry"),
    T("rstxt-service", "hidden_files", "skip_hidden_off_admits_hidden_dir_contents_and_rescan_stays_identical"),
    T("rstxt-service", "hidden_files", "hidden_root_dotfile_follows_skip_hidden"),
    T("rstxt-service", "hidden_files", "notify_events_for_hidden_paths_never_reach_the_index"),
)

SYMLINK = (
    T("rstxt-service", "symlink_roots", "symlinked_root_yields_one_registry_row_per_file_across_walk_and_notify", "unix"),
    T("rstxt-service", "symlink_roots", "deleting_through_a_symlinked_root_leaves_no_registry_row", "unix"),
    T("rstxt-service", "symlink_roots", "rescan_of_a_symlinked_root_stays_idempotent", "unix"),
)

WATCH = (
    T("rstxt-service", "watch_toggle", "watch_disabled_at_start_ignores_changes_until_turned_on"),
    T("rstxt-service", "watch_toggle", "watch_enabled_at_start_indexes_immediately_and_stops_when_off"),
    T("rstxt-service", "notify", "notify_add_modify_delete_updates_search_results"),
)

OFFICE = (
    T("rstxt-service", "doc_ppt_indexing", "doc_ppt_corpus_is_indexed_searchable_and_refusals_are_visible"),
    T("rstxt-parsers", "lib", "wps_and_et_aliases_extract_through_the_default_registry"),
    T("rstxt-core", "lib", "wps_extensions_are_office_aliases_not_new_formats"),
)

LIAR = (
    T("rstxt-parsers", "lib", "reverse_sibling_liars_extract_through_the_declared_entry"),
    T("rstxt-parsers", "lib", "liar_xlsx_extension_is_read_as_biff8"),
    T("rstxt-parsers", "lib", "liar_doc_extension_is_read_by_the_ooxml_word_parser"),
    T("rstxt-parsers", "lib", "ppt_reverse_liar_routes_to_the_ooxml_slide_parser"),
)

UNLOCK = (
    T("rstxt-service", "unlock_e2e", "wrong_password_keeps_the_encrypted_state_then_the_right_one_indexes"),
    T("rstxt-service", "unlock_e2e", "unlocking_a_not_encrypted_file_is_just_a_forced_reextract"),
)

LOCAL_IN_PLACE = T("rstxt-service", "lib", "local_index_built_in_place_and_main_library_unchanged")
LOCAL_UNWRITABLE = T("rstxt-service", "lib", "unwritable_local_root_is_skipped_and_main_library_starts")
LOCAL_REJECT_BEFORE_CREATE = T("rstxt-service", "lib", "start_in_rejects_invalid_local_root_before_creating_anything")
LOCAL_FAILURE_MERGE = T("rstxt-service", "lib", "failure_reports_merge_across_main_and_local_registries")
LOCAL_GLOBAL_EMPTY = T("rstxt-service", "lib", "local_root_content_never_enters_global_library")
LOCAL_SKIPPED_NO_FALLBACK = T("rstxt-service", "lib", "skipped_local_root_never_falls_back_to_global")
LOCAL_DELETE_CLEARS = T("rstxt-service", "lib", "deleting_local_root_clears_rows_in_both_libraries")
LOCAL_STALE_SWEPT = T("rstxt-service", "lib", "stale_global_rows_for_local_root_are_swept_on_upgrade")
LOCAL_SELF_INDEX_OFF = T("rstxt-service", "lib", "self_index_stays_excluded_with_hidden_scanning_off")
LOCAL_PRUNE_HIDDEN_ON = T("rstxt-service", "lib", "local_index_dir_is_pruned_even_with_hidden_scanning_on")
LOCAL_ADMIT_OFF = T("rstxt-service", "lib", "admit_ignores_local_index_files_when_hidden_scanning_is_off")
LOCAL_DIR_SPELLING = T("rstxt-service", "lib", "local_index_dir_keeps_the_configured_root_spelling")
LOCAL_ROOTS_ROUNDTRIP = T("rstxt-service", "lib", "local_index_roots_round_trip_and_path_derivation")
LOCAL_EVENT_DROP = T("rstxt-service", "lib", "drain_bucket_drops_events_of_skipped_local_root")
LOCAL_LONGEST_ROOT = T("rstxt-service", "lib", "target_index_routes_by_longest_local_root")
LOCAL = (
    LOCAL_IN_PLACE,
    LOCAL_UNWRITABLE,
    LOCAL_REJECT_BEFORE_CREATE,
    LOCAL_FAILURE_MERGE,
    LOCAL_GLOBAL_EMPTY,
    LOCAL_SKIPPED_NO_FALLBACK,
    LOCAL_DELETE_CLEARS,
    LOCAL_STALE_SWEPT,
    LOCAL_SELF_INDEX_OFF,
    LOCAL_PRUNE_HIDDEN_ON,
    LOCAL_ADMIT_OFF,
    LOCAL_DIR_SPELLING,
    LOCAL_ROOTS_ROUNDTRIP,
    LOCAL_EVENT_DROP,
    LOCAL_LONGEST_ROOT,
)

GATE_NESTED = T("rstxt-service", "lib", "validate_rejects_nested_roots")
GATE_ANCESTOR_ORDER = T("rstxt-service", "lib", "validate_names_ancestor_first_regardless_of_config_order")
GATE_DISJOINT = T("rstxt-service", "lib", "validate_accepts_disjoint_roots")
GATE_EQUAL = T("rstxt-service", "lib", "validate_accepts_equal_local_and_include_root")
GATE_LOCAL_SUBSET = T("rstxt-service", "lib", "validate_rejects_local_root_outside_include_roots")
GATE_SYMLINK = T("rstxt-service", "lib", "validate_rejects_symlink_alias_nesting", "unix")
GATE_CASE = T("rstxt-service", "lib", "validate_accepts_case_different_equal_roots", "windows")
GATE_SAVE_REFUSES = T("rstxt-service", "lib", "save_refuses_invalid_subset_without_writing_file")
GATE_GOLDEN = T("rstxt-service", "lib", "golden_fixture_service_load_pairs_roots_and_dirs_without_rewriting")
GATE_OLD_CONFIG = T("rstxt-service", "lib", "old_config_loads_without_local_index_roots")
GATE_MALFORMED = T("rstxt-service", "lib", "malformed_config_is_an_error_on_both_sides")
GATE = (
    GATE_NESTED,
    GATE_ANCESTOR_ORDER,
    GATE_DISJOINT,
    GATE_EQUAL,
    GATE_LOCAL_SUBSET,
    GATE_SYMLINK,
    GATE_CASE,
    GATE_SAVE_REFUSES,
    GATE_GOLDEN,
    GATE_OLD_CONFIG,
    GATE_MALFORMED,
)

MULTI_DISJOINT_SUM = T("rstxt-core", "lib", "multi_search_disjoint_libraries_sum_totals_and_keep_paths_unique")
MULTI_ONE_READER_EQUALS = T("rstxt-core", "lib", "multi_search_with_one_reader_equals_the_single_library_path")
MULTI_FASTPATH_IDENTICAL = T("rstxt-core", "lib", "multi_single_reader_fast_path_is_identical_to_single_search_in_both_modes")
MULTI_WINDOW_AFTER_MERGE = T("rstxt-core", "lib", "multi_search_applies_the_window_after_the_merge")
MULTI_TOTAL_WINDOW_FREE = T("rstxt-core", "lib", "multi_search_total_is_a_window_independent_sum_of_disjoint_libraries")
MULTI_LEGACY_IDENTICAL = T("rstxt-core", "lib", "multi_disjoint_fast_path_matches_legacy_full_merge_in_both_modes")
MULTI_TOTAL_UNEQUAL = T("rstxt-core", "lib", "multi_disjoint_total_is_sum_of_distinct_counts_for_unequal_libraries")
MULTI_FUZZY_BOUNDED = T("rstxt-core", "lib", "multi_search_fuzzy_mode_uses_bounded_topdocs_and_keeps_sum_total")
MULTI_GUARD_TRUNCATED = T("rstxt-core", "lib", "multi_guard_truncated_read_matches_legacy_full_merge_in_both_modes")
MULTI = (
    MULTI_DISJOINT_SUM,
    MULTI_ONE_READER_EQUALS,
    MULTI_FASTPATH_IDENTICAL,
    MULTI_WINDOW_AFTER_MERGE,
    MULTI_TOTAL_WINDOW_FREE,
    MULTI_LEGACY_IDENTICAL,
    MULTI_TOTAL_UNEQUAL,
    MULTI_FUZZY_BOUNDED,
    MULTI_GUARD_TRUNCATED,
)

SET_ROUTE_BY_ROOT = T("rstxt-core", "lib", "reader_for_routes_by_root_and_the_longest_root_wins")
SET_NO_FALLBACK = T("rstxt-core", "lib", "missing_body_in_the_owning_library_never_falls_back_to_main")
SET_PAIRED_ROOTS = T("rstxt-core", "lib", "from_data_paths_uses_paired_roots_and_never_creates_a_missing_local")
SET_STRICT_DRIFT = T("rstxt-core", "lib", "strict_controls_only_missing_and_drift_is_always_refused")
APP_SET_ROUTE_DEGRADES = T("rstxt-app", "lib", "reader_set_routes_preview_by_path_and_degrades_to_main")
APP_SET_NO_FALLBACK = T("rstxt-app", "lib", "library_set_preview_does_not_fall_back_when_the_owner_has_no_body")
LIBRARY_SET = (
    SET_ROUTE_BY_ROOT,
    SET_NO_FALLBACK,
    SET_PAIRED_ROOTS,
    SET_STRICT_DRIFT,
    APP_SET_ROUTE_DEGRADES,
    APP_SET_NO_FALLBACK,
)

AGENT_PATHS_DERIVE = T("rstxt-core", "lib", "data_paths_derives_local_index_dirs_from_config_without_writing")
AGENT_CONFIG_NO_LOCAL = T("rstxt-core", "lib", "config_without_local_roots_degrades_to_a_single_library")
AGENT_MALFORMED_DEGRADES = T("rstxt-core", "lib", "malformed_config_degrades_to_no_local_indexes_without_writing")
AGENT_READONLY_LEDGERS = T("rstxt-core", "lib", "readonly_queries_report_the_same_ledgers_and_never_touch_the_file")
AGENT_INDEX_NO_CREATE = T("rstxt-core", "lib", "index_reader_opens_existing_index_and_never_creates_one")
AGENT_CLI_JSON_READONLY = T("rstxt-agent", "cli_mcp", "cli_search_preview_stats_failures_are_json_and_read_only")
AGENT_MCP_TOOLS = T("rstxt-agent", "cli_mcp", "mcp_stdio_answers_initialize_list_call_and_errors")
AGENT_RO = (
    AGENT_PATHS_DERIVE,
    AGENT_CONFIG_NO_LOCAL,
    AGENT_MALFORMED_DEGRADES,
    AGENT_READONLY_LEDGERS,
    AGENT_INDEX_NO_CREATE,
    AGENT_CLI_JSON_READONLY,
    AGENT_MCP_TOOLS,
)

PREVIEW_PURE = (
    N("preview-tools", "previewHits reproduces the CRLF text-line DOM baseline"),
    N("preview-tools", "previewHits keeps line numbers across continued chunks"),
    N("preview-tools", "bucketOf clamps and is NaN-safe; bucketCounts tallies"),
    N("preview-tools", "snippet windows around the match with ellipses"),
    N("preview-tools", "phraseLines keeps only lines with two or more distinct terms"),
    N("preview-session", "F3 walks forward and wraps back to the first hit"),
    N("preview-session", "Shift+F3 walks backward and wraps to the last hit"),
)

PREVIEW_TABLE = (
    N("preview-tools", "previewHits pins table hits per cell, not per joined row"),
    N("preview-tools", "overlapping outer and inner matches never bleed (exact per-char split)"),
    N("preview-tools", "previewHits passes innerTerm explicitly: find splits outer marks"),
    N("preview-tools", "detectHeaderRow finds a text header followed by numeric data"),
    N("preview-session", "table windows advance by row and report the widest row"),
)

EXPLAIN = (
    N("explain", "precedence | < & < ! renders without adding parens of its own"),
    N("explain", "full-width operators produce the same shape as ascii ones"),
    N("explain", "curly and straight quotes both arrive as one phrase clause"),
    N("explain", "dangling-operator input produces no clauses either"),
)

FILTER_VECTORS = (N("filter-vectors", "vector table covers the required timezones and registers TS-only cases"),)

PREVIEW_SESSION = (
    N("preview-session", "the tail handed to the renderer drops a trailing CR"),
    N("preview-session", "a superseded session ignores late responses"),
    N("preview-session", "a non-disk body replaces whatever is on screen"),
)

LAUNCH = (
    T("rstxt-app", "lib", "cli_parses_all_three_flags"),
    T("rstxt-app", "lib", "url_rejects_a_missing_action"),
    T("rstxt-app", "lib", "url_rejects_an_unknown_action"),
    T("rstxt-app", "lib", "argv_prefers_url_over_flags"),
    T("rstxt-app", "lib", "relocation_replaces_existing_config_in_target"),
)

HOTKEY = (
    T("rstxt-app", "lib", "parse_q_state_reads_both_flags_and_defaults_to_focus"),
    T("rstxt-app", "lib", "default_accelerator_parses"),
    T("rstxt-app", "lib", "invalid_accelerator_reports_a_reason"),
    T("rstxt-app", "lib", "classify_reserved_static_table_and_aliases"),
)

TRAY = (
    T("rstxt-app", "lib", "status_labels_are_localized_and_stay_short"),
    T("rstxt-app", "lib", "mapping_covers_every_status_branch"),
    T("rstxt-app", "lib", "close_hides_instead_of_quitting"),
)


# ---------------------------------------------------------------------------
# The ledger: one claim per checklist item in the eighteen owned sections
# ---------------------------------------------------------------------------
#
# Keys are the stable checklist identities. A claim is never inferred: every
# item is named explicitly, so an unlisted item fails the run instead of
# silently defaulting to "covered" or "open".

MAPPING: dict[str, Claim] = {
    # ---- A. merged on main, waiting for a human --------------------------
    "A.1": part(
        WINDOW,
        *SORT_ORDER,
        note="默认序（score 主 + mtime 次）已断言；条目正文的分页排序用例已随 #70 删除，表头三态只能点",
    ),
    "A.2": RETIRED_CLAIM,
    "A.3": part(VISUAL, *HIGHLIGHT, note="terms 集合与 NOT 排除已断言；<mark> 落在词上只能眼看"),
    "A.4": part(
        WINDOW,
        *PREVIEW_DISK,
        note="磁盘分块 / 快照回退 / 不可读回退已断言；预览空态文案在窗口里",
    ),
    "A.5": part(WINDOW, *RELOCATE, note="指针 / env / 不可达回退 / 新目录重建已断言；设置页改址与重启交互"),
    "A.6": part(WINDOW, *SYNTAX, note="全角等价 / 未闭合引号 / 正则护栏已断言；正则按钮 disabled 与反馈行红字"),
    "A.7": opn(HUMAN, "访达定位与「没有删除旧目录按钮」只能人眼核对"),
    "A.8": wrap(
        "pdf_stress",
        *PDF_STRESS,
        note="PDF 字符上限 / 尾部 / 坏 PDF 断言由既有 cargo 闸门跑；本命令只验测试仍存在，不重跑、不冒称本次执行",
    ),
    "A.9": opn(WINDOW, "失败汇总行与失败面板下钻只能眼看；后端账本由 A.8 覆盖"),
    "A.10": wrap(
        "csv_tsv_indexing",
        *CSV_INDEX,
        note="CSV/TSV/XLSX 入索引与 GBK 解码断言由既有 cargo 闸门跑；本命令只验测试仍存在，不重跑、不冒称本次执行",
    ),
    "A.11": opn(VISUAL, "摘要与预览里的中文排版、<mark> 与字体回退只能眼看"),
    "A.12": part(
        WINDOW,
        T("rstxt-service", "service_e2e", "stale_schema_is_rebuilt_on_start"),
        note="旧 schema 启动重建已断言；下拉切换与保存不崩只能点",
    ),
    "A.13": part(
        WINDOW,
        T("rstxt-core", "lib", "ext_prefix_is_plain_text_now"),
        note="ext: 按普通词切词已断言；输入框里的实际匹配只能手测",
    ),
    "A.14": part(
        WINDOW,
        T("rstxt-core", "lib", "empty_query_is_an_error"),
        T("rstxt-core", "lib", "count_and_search_with_total_share_the_empty_query_guard"),
        note="空查询守卫已断言；界面旧结果清空与反馈行残留只能看",
    ),
    "A.15": opn(HUMAN, "网页首次使用必须人开浏览器；其解析 / 回写 / HTTP 层由 #240 的 test_checklist_web.py 自测"),
    # ---- B. in development, retest after merge ---------------------------
    "B.1": part(
        WINDOW,
        T("rstxt-app", "lib", "close_hides_instead_of_quitting"),
        note="关窗只隐藏已断言；托盘图标出现与进程常驻只能系统侧观察",
    ),
    "B.2": opn(WINDOW, "托盘四项菜单行为（暂停 / 恢复 / 立即扫描 / 退出）只能点"),
    "B.3": part(
        WINDOW,
        *TRAY,
        note="状态词表与分支映射已断言；托盘刷新时序与四态切换只能盯",
    ),
    "B.4": opn(OS_NATIVE, "退出后进程结束与菜单栏残留只能系统侧观察"),
    "B.5": part(
        OS_NATIVE,
        *HOTKEY,
        note="热键解析 / 分类 / 预留表 / q 状态解析已断言；OS 注册、唤起与自启读回只能实机",
    ),
    "B.6": part(WINDOW, *WATCH, note="watcher 开关语义与事件通道已断言；设置勾选、保存与状态行"),
    "B.7": part(VISUAL, *PREVIEW_DISK, *PREVIEW_SESSION, note="分块续读 / 快照替换 / 会话状态机已断言；横滚与行号粘性"),
    "B.8": part(VISUAL, *PREVIEW_TABLE, note="表格窗口步进 / 表头探测 / 单元格 snippet 已断言；网格渲染"),
    "B.9": part(VISUAL, *PREVIEW_PURE, note="命中投影 / 直方图 / 短语共现纯函数已断言；面板排版与联动"),
    "B.10": part(
        WINDOW,
        T("rstxt-core", "lib", "precise_matches_a_literal_across_word_boundaries"),
        T("rstxt-core", "lib", "precise_literal_needs_contiguous_characters"),
        T("rstxt-core", "lib", "precise_matching_is_case_folded_on_both_sides"),
        T("rstxt-core", "lib", "precise_matches_a_substring_of_the_file_name"),
        T("rstxt-core", "lib", "multi_atom_and_is_per_file_not_per_line"),
        T("rstxt-core", "lib", "over_budget_the_total_degrades_to_a_lower_bound"),
        note="字面量 / 大小写 / 文件名 / 预算已断言；「查询中…」遮罩与 spinner",
    ),
    "B.11": part(
        VISUAL,
        T("rstxt-core", "lib", "verify_budget_is_the_documented_ceiling"),
        T("rstxt-core", "lib", "within_budget_the_total_is_exact"),
        T("rstxt-core", "lib", "over_budget_the_total_degrades_to_a_lower_bound"),
        T("rstxt-core", "lib", "fuzzy_never_reports_a_lower_bound"),
        note="下界标志语义已断言；计数行「≥ N」文案与双语切换",
    ),
    "B.12": opn(WINDOW, "提交制（回车 / 按钮 / 模式切换三条路径）只能手点"),
    "B.13": part(
        WINDOW,
        T("rstxt-service", "notify", "unwatchable_root_is_skipped_and_logged_not_fatal", "unix"),
        T("rstxt-service", "service_e2e", "unwatchable_scan_root_does_not_block_service_start"),
        note="坏根跳过 + watcher.log + 不阻断启动已断言（Unix 用例）；窗口照常出现只能看",
    ),
    "B.14": opn(OS_NATIVE, "跟随系统主题只能切系统外观验证"),
    "B.15": part(WINDOW, *HIDDEN, note="隐藏目录 / 根级点文件 / notify 规则已断言；设置勾选与下轮清扫"),
    "B.16": part(
        OS_NATIVE,
        *SYMLINK,
        note="Unix 符号链接增删改与幂等重扫已断言；macOS /var 别名与「立即扫描」交互",
    ),
    "B.17": RETIRED_CLAIM,
    "B.18": RETIRED_CLAIM,
    "B.19": part(
        WINDOW,
        T("rstxt-service", "hidden_files", "skip_hidden_off_admits_hidden_dir_contents_and_rescan_stays_identical"),
        T("rstxt-service", "hidden_files", "skip_hidden_on_prunes_hidden_directories_from_hits_and_registry"),
        T("rstxt-service", "lib", "save_then_load_round_trips"),
        note="隐藏目录进出索引与配置往返已断言；checkbox -> config.toml 走 IPC，只能点",
    ),
    "B.20": part(
        VISUAL,
        T("rstxt-core", "lib", "limit_is_respected"),
        T("rstxt-core", "lib", "count_reports_total_beyond_limit"),
        T("rstxt-core", "search_with_total", "total_equals_count_under_limit_and_offset_matrix"),
        note="窗口 / 计数 / offset 矩阵已断言；虚拟滚动与三态表头只能拖",
    ),
    "B.21": part(WINDOW, *FILTER_VECTORS, note="筛选向量跨时区重入已断言；chips、面板与角标交互"),
    "B.22": opn(VISUAL, "设置两栏 TOC 与 scrollspy 的视觉与滚动联动"),
    "B.23": opn(VISUAL, "抽屉宽度、分区折叠与 TOC 跳转的视觉"),
    "B.24": opn(WINDOW, "保存按钮位置与脏状态只能点"),
    "B.25": opn(WINDOW, "设置现有交互回归（改址向导 / 保存 / 折叠）只能点"),
    "B.26": part(
        WINDOW,
        *OFFICE,
        T("rstxt-service", "csv_tsv_indexing", "csv_tsv_xlsx_corpus_is_indexed_and_searchable"),
        note="docx/pptx/xlsx 正文抽取与可搜已断言；预览与多 sheet 展示",
    ),
    "B.27": part(
        WINDOW,
        T("rstxt-service", "doc_ppt_indexing", "doc_ppt_corpus_is_indexed_searchable_and_refusals_are_visible"),
        note="doc/ppt 抽取与拒绝可见已断言；预览正文只能看",
    ),
    "B.28": opn(WINDOW, "排除规则块折叠与 textarea 保存只能点"),
    "B.29": opn(WINDOW, "扫描中点保存不假死是体感项"),
    "B.30": opn(VISUAL, "字体与配色只能看"),
    "B.31": opn(VISUAL, "空文件预览空态只能看"),
    "B.32": part(WINDOW, *EXPLAIN, *SYNTAX, note="解释树与全角等价已断言；? 速查面板交互"),
    "B.33": part(WINDOW, *EXPLAIN, note="解释树由后端解析驱动已断言；面板呈现与展开"),
    "B.34": part(WINDOW, *FILTER_VECTORS, note="排除极性向量已断言；结果内排除的 chips 交互"),
    "B.35": opn(VISUAL, "查询遮罩与 spinner 的出现时机是视觉项"),
    "B.36": part(WINDOW, *LEDGER, note="两本账、五组计数与下钻行数已断言；双分区面板与 CSV 导出"),
    "B.37": wrap(
        "cli_mcp",
        *AGENT_RO,
        note="CLI/MCP JSON 形状、只读零写与双轨断言由既有 cargo 闸门跑（ipc_seam 场景同款）；本命令只验存在，不重跑、不冒称本次执行",
    ),
    "B.38": part(OS_NATIVE, *LAUNCH, note="命令行 / URL 解析与合并已断言；冷启动窗口预填只能实机"),
    "B.39": opn(OS_NATIVE, "单实例转发只能起两个进程观察"),
    "B.40": opn(OS_NATIVE, "rstxt:// 只在打包产物注册，方案冷/热启动只能实机"),
    "B.41": part(
        OS_NATIVE,
        T("rstxt-app", "lib", "url_rejects_a_missing_action"),
        T("rstxt-app", "lib", "url_rejects_an_unknown_action"),
        note="launch:* 错误码已断言；反馈行红字与结果不清空只能看",
    ),
    "B.42": part(VISUAL, *PREVIEW_SESSION, *PREVIEW_DISK, note="会话状态机 / 快照标注 / 迟到响应已断言；F3 体感与连续行号"),
    "B.43": part(OS_NATIVE, *TRAY, note="状态词与菜单文案（zh/en）已断言；托盘实际刷新与语言切换"),
    "B.44": opn(OS_NATIVE, "菜单栏只留图标、状态走 tooltip 只能系统侧观察"),
    "B.45": opn(HUMAN, "覆盖率报告首次联网运行需人读报告；其解析 / 判定由 #241 的 test_coverage.py 自测"),
    "B.46": opn(
        HUMAN,
        "本条验证的是套件自身：①–④ 由结构守卫与三类探针在运行时断言，但「读一遍报告确认口径」只能人做；本切片不替人勾选",
    ),
    # ---- C. deferred -----------------------------------------------------
    "C.1": opn(DEFERRED, "UI 截图审计轮等 A/B 全绿后再排"),
    "C.2": part(CORPUS, *SCAN_INCR, note="增删改正确性已断言；1 万文件首屏 <1s 未测（无该规模语料）"),
    # ---- F. scan problem classification ---------------------------------
    "F.1": part(WINDOW, *OFFICE, note="WPS/ET 抽取与文档/表格类别已断言；预览正文只能看"),
    "F.2": part(WINDOW, *LIAR, note="按声明扩展名路由到真实解析器已断言；结果行分类显示只能看"),
    "F.3": wrap(
        "doc_ppt_indexing",
        T("rstxt-service", "coverage_report", "an_encrypted_office_file_is_a_failure_row_in_its_own_group_not_a_coverage_row"),
        T("rstxt-service", "unindexed_groups", "one_scan_fills_exactly_the_five_groups_and_keeps_the_ledgers_disjoint"),
        T("rstxt-service", "doc_ppt_indexing", "doc_ppt_corpus_is_indexed_searchable_and_refusals_are_visible"),
        note="加密组归属与 fail_reason='encrypted' 的 doc/ppt 断言由既有 cargo 闸门跑；本命令只验存在、不重跑（另两条账本断言由本命令的 cargo 组执行），不把 doc/ppt 冒称本次执行",
    ),
    "F.4": part(WINDOW, *LEDGER, note="五组计数、下钻行数与两账互斥已断言；面板并列展示"),
    "F.5": opn(CORPUS, "真实语料 D:\\work\\材料 的 215 条基线无法合成；数字对不上必须停"),
    # ---- G. sticky line numbers -----------------------------------------
    "G.1": opn(VISUAL, "行号 sticky、不透明底与亮暗主题可读性只能看"),
    # ---- H. unlock ------------------------------------------------------
    "H.1": part(WINDOW, *UNLOCK, note="解锁后 status=indexed、可搜、签名跳过已断言；密码层与面板刷新"),
    "H.2": part(WINDOW, *UNLOCK, note="错误密码状态不变已断言；红字文案与输入全选"),
    "H.3": opn(CORPUS, "unlock_e2e 只造 .xls 样本；加密 docx/pptx 需 Office/WPS 另存"),
    "H.4": part(CORPUS, *UNLOCK, note="「已索引后不再需要密码」已断言；config/meta.db/日志无密码字样未逐字断言"),
    "H.5": part(
        WINDOW,
        T("rstxt-service", "lib", "failure_snapshot_answers_while_the_scanner_is_busy"),
        T("rstxt-service", "lib", "reparse_group_answers_busy_while_the_scanner_is_held"),
        note="busy 期间快照与重解析可答已断言；「正在扫描」提示与不冻结窗口",
    ),
    # ---- V. local index stage 1 -----------------------------------------
    "V.1": part(
        CORPUS,
        LOCAL_IN_PLACE,
        LOCAL_UNWRITABLE,
        LOCAL_REJECT_BEFORE_CREATE,
        LOCAL_FAILURE_MERGE,
        LOCAL_GLOBAL_EMPTY,
        LOCAL_ROOTS_ROUNDTRIP,
        GATE_LOCAL_SUBSET,
        note="就地建库 / 布局拼写 / root 必须在 include_roots 内已断言；复制、删除目录随目录走只能手测",
    ),
    "V.2": auto(LOCAL_SELF_INDEX_OFF, LOCAL_PRUNE_HIDDEN_ON, LOCAL_ADMIT_OFF, note="skip_hidden 开/关与 exclude_dirs 下自索引剪枝均为断言"),
    "V.3": part(OS_NATIVE, LOCAL_UNWRITABLE, LOCAL_SKIPPED_NO_FALLBACK, note="只读跳过与不回退全局已断言；真实权限与日志行只能实机"),
    # ---- W. fan-out -----------------------------------------------------
    "W.1": part(
        WINDOW,
        T("rstxt-core", "lib", "multi_search_disjoint_libraries_sum_totals_and_keep_paths_unique"),
        T("rstxt-core", "lib", "multi_search_with_one_reader_equals_the_single_library_path"),
        note="跨库去重 / total / 排序口径已断言；翻页体感与列表呈现",
    ),
    "W.2": part(VISUAL, SET_ROUTE_BY_ROOT, SET_NO_FALLBACK, SET_PAIRED_ROOTS, note="按 path 路由到所属库且不回落主库已断言；表格 / hover 呈现"),
    "W.3": part(
        WINDOW,
        T("rstxt-service", "lib", "failure_reports_merge_across_main_and_local_registries"),
        *LEDGER,
        note="主 + 就地账本合并、按 path 去重、两账互斥已断言；面板与 headline",
    ),
    "W.4": part(
        WINDOW,
        T("rstxt-core", "lib", "config_without_local_roots_degrades_to_a_single_library"),
        T("rstxt-core", "lib", "multi_single_reader_fast_path_is_identical_to_single_search_in_both_modes"),
        AGENT_CLI_JSON_READONLY,
        note="单库退化与双轨只读已断言；逐字节 UI 回归只能对比",
    ),
    # ---- X. agent over local libraries ----------------------------------
    "X.1": part(
        CORPUS,
        AGENT_PATHS_DERIVE,
        T("rstxt-core", "lib", "multi_search_disjoint_libraries_sum_totals_and_keep_paths_unique"),
        AGENT_CLI_JSON_READONLY,
        note="配置派生与跨库合并已断言；agent 端到端就地库无无头扫描入口，真实库只能手测",
    ),
    "X.2": part(CORPUS, SET_ROUTE_BY_ROOT, SET_NO_FALLBACK, SET_PAIRED_ROOTS, note="按 path 定位库已断言；真实就地库预览与删除后不残留"),
    "X.3": part(
        CORPUS,
        AGENT_READONLY_LEDGERS,
        AGENT_INDEX_NO_CREATE,
        T("rstxt-core", "lib", "missing_registry_is_refused_instead_of_created"),
        note="只读查询零写 / 不建库已断言；就地库 index 与 meta.db 的 mtime 对比需真实库",
    ),
    "X.4": part(
        CORPUS,
        AGENT_CONFIG_NO_LOCAL,
        T("rstxt-core", "search_with_total", "search_with_total_errors_match_the_old_pair"),
        note="单库退化已断言；无阶段 3 前基线可逐字节对比",
    ),
    "X.5": ptr("阶段 4 边界（正文不进全局库）由 Y 节与 #213 收口；本条只是交叉引用，没有独立断言"),
    # ---- Y. stage 4 write isolation -------------------------------------
    "Y.1": part(
        CORPUS,
        LOCAL_GLOBAL_EMPTY,
        LOCAL_IN_PLACE,
        LOCAL_STALE_SWEPT,
        note="全局零行、残行清扫、就地建库已断言；复制目录与 sqlite 人工核对",
    ),
    "Y.2": part(
        WINDOW,
        T("rstxt-service", "lib", "failure_reports_merge_across_main_and_local_registries"),
        T("rstxt-core", "lib", "multi_search_disjoint_libraries_sum_totals_and_keep_paths_unique"),
        note="合并 / 去重 / 两账已断言；预览与未索引面板呈现",
    ),
    "Y.3": part(WINDOW, LOCAL_DELETE_CLEARS, note="删除就地 root 后两库清行已断言；运行中删目录与 watcher 冷却体感"),
    "Y.4": opn(CORPUS, "移动 / 重命名后需重建：没有无头断言，须真实目录移动 + 重启"),
    "Y.5": part(
        OS_NATIVE,
        LOCAL_UNWRITABLE,
        LOCAL_SKIPPED_NO_FALLBACK,
        LOCAL_EVENT_DROP,
        note="只读跳过、不回退全局、跳过库事件被丢弃已断言；真实权限与日志",
    ),
    "Y.6": part(CORPUS, AGENT_READONLY_LEDGERS, AGENT_PATHS_DERIVE, note="只读契约与配置派生已断言；就地库 mtime 前后对比"),
    "Y.7": auto(LOCAL_SELF_INDEX_OFF, LOCAL_PRUNE_HIDDEN_ON, note="点前缀与 exclude_dirs 双保险、开启隐藏扫描仍剪枝均为断言"),
    # ---- AH. disjoint-root gate -----------------------------------------
    "AH.1": part(
        WINDOW,
        GATE_NESTED,
        GATE_ANCESTOR_ORDER,
        GATE_SAVE_REFUSES,
        note="嵌套拒绝、祖先优先排序、拒绝时不写文件已断言；设置页错误文案与表单恢复",
    ),
    "AH.2": part(
        WINDOW,
        LOCAL_REJECT_BEFORE_CREATE,
        GATE_NESTED,
        note="启动期拒绝且不建库已断言；窗口侧错误展示与修正后重启",
    ),
    "AH.3": part(
        OS_NATIVE,
        GATE_DISJOINT,
        GATE_LOCAL_SUBSET,
        GATE_EQUAL,
        GATE_SYMLINK,
        GATE_CASE,
        note="不相交 / 相等 / 别名拒绝已断言；Windows 实机大小写与 junction 拼接",
    ),
    "AH.4": part(
        OS_NATIVE,
        GATE_OLD_CONFIG,
        T("rstxt-service", "lib", "load_partial_file_fills_defaults"),
        T("rstxt-service", "lib", "missing_config_is_default_on_service_and_empty_on_core"),
        note="load() 宽松与旧配置默认值已断言；热键 / 托盘 / 右键三条旁路只能实机",
    ),
    # ---- AI. single-library fast path -----------------------------------
    "AI.1": part(
        WINDOW,
        MULTI_FASTPATH_IDENTICAL,
        MULTI_ONE_READER_EQUALS,
        T("rstxt-core", "search_with_total", "total_equals_count_across_multi_shard_text_code_csv_xlsx"),
        note="快路与单库逐项等价已断言；计数行、下界提示与体感",
    ),
    "AI.2": part(
        WINDOW,
        MULTI_FASTPATH_IDENTICAL,
        MULTI_FUZZY_BOUNDED,
        T("rstxt-core", "lib", "fuzzy_never_reports_a_lower_bound"),
        note="两种模式的快路等价与模糊不下界已断言；模糊 UI 表现",
    ),
    "AI.3": part(
        VISUAL,
        MULTI_WINDOW_AFTER_MERGE,
        MULTI_TOTAL_WINDOW_FREE,
        T("rstxt-core", "search_with_total", "total_equals_count_under_limit_and_offset_matrix"),
        note="窗口下推与 total 与窗口无关已断言；滚动追加顺序",
    ),
    "AI.4": part(WINDOW, AGENT_CLI_JSON_READONLY, MULTI_FASTPATH_IDENTICAL, note="agent 侧快路与 CLI JSON 已断言；桌面 UI 需要窗口"),
    "AI.5": part(
        HUMAN,
        BENCH,
        MULTI_FASTPATH_IDENTICAL,
        note="基准 harness 与 total 恒等式已执行；与文档基线的 min/median 对比须人读，不得删不利采样",
    ),
    # ---- AJ. merged fast path -------------------------------------------
        "AJ.1": part(
        WINDOW,
        MULTI_LEGACY_IDENTICAL,
        MULTI_DISJOINT_SUM,
        MULTI_GUARD_TRUNCATED,
        note="与旧全量合并逐字段一致已断言；UI 顺序、体感与跨库无重复",
    ),
    "AJ.2": part(
        WINDOW,
        MULTI_TOTAL_UNEQUAL,
        MULTI_TOTAL_WINDOW_FREE,
        BENCH,
        note="total = 各库 distinct 求和、与窗口无关已断言（基准恒等式另证）；翻页体感",
    ),
    "AJ.3": part(WINDOW, MULTI_LEGACY_IDENTICAL, AGENT_CLI_JSON_READONLY, note="两表面共用同一合并函数（纯函数层）已断言；桌面侧需窗口"),
    "AJ.4": part(
        CORPUS,
        AGENT_READONLY_LEDGERS,
        AGENT_PATHS_DERIVE,
        AGENT_INDEX_NO_CREATE,
        note="只读零写已断言；就地库 index / meta.db mtime 对比需真实库",
    ),
    "AJ.5": part(HUMAN, BENCH, MULTI_LEGACY_IDENTICAL, note="locals 1/4 基准已执行；改善幅度与文档基线对照须人读"),
    "AJ.6": part(WINDOW, GATE_NESTED, LOCAL_REJECT_BEFORE_CREATE, note="嵌套一律拒绝、没有运行时慢路已断言；保存 / 启动提示"),
    # ---- AK. rootset ----------------------------------------------------
    "AK.1": part(
        OS_NATIVE,
        T("rstxt-core", "lib", "windows_junction_two_spellings_key_back_to_configured_root", "windows"),
        SET_ROUTE_BY_ROOT,
        note="双拼写归一与最长根归属已断言；Windows 实机 preview / snippet",
    ),
    "AK.2": part(
        OS_NATIVE,
        T("rstxt-core", "lib", "windows_drive_letter_case_and_dot_component_fold", "windows"),
        T("rstxt-service", "lib", "windows_root_matching_is_case_insensitive", "windows"),
        GATE_CASE,
        T("rstxt-app", "lib", "reader_set_routes_windows_paths_case_insensitively", "windows"),
        note="盘符折叠、扫描匹配、相等写法、预览路由已断言（Windows）；主键拼写只能实机",
    ),
    # ---- AL. LibraryLayout ----------------------------------------------
    "AL.1": part(
        WINDOW,
        GATE_GOLDEN,
        T("rstxt-service", "lib", "save_then_load_round_trips"),
        LOCAL_ROOTS_ROUNDTRIP,
        note="两侧派生一致 / 配置往返 / 就地路径派生已断言；设置页保存后重启",
    ),
    "AL.2": part(
        WINDOW,
        AGENT,
        AGENT_MALFORMED_DEGRADES,
        GATE_MALFORMED,
        note="agent 坏配置降级查询已实跑；service Err 与桌面展示",
    ),
    # ---- AM. previewHits ------------------------------------------------
    "AM.1": part(VISUAL, *PREVIEW_PURE, note="三处同源 / CRLF / 跨分块纯函数已断言；DOM、⌃⌄ 与实际 F3"),
    "AM.2": part(VISUAL, *PREVIEW_TABLE, note="单元格 snippet 与 pv-hit/pv-both 已断言；Windows 原生表格渲染"),
    # ---- AN. LibrarySet -------------------------------------------------
    "AN.1": part(
        CORPUS,
        APP_SET_NO_FALLBACK,
        SET_STRICT_DRIFT,
        T("rstxt-app", "lib", "search_payload_multi_sums_totals_across_disjoint_libraries"),
        note="归属不回退主库已断言；真实就地库 PDF 的 source:extract 只能手测",
    ),
    "AN.2": part(
        WINDOW,
        SET_ROUTE_BY_ROOT,
        SET_NO_FALLBACK,
        T("rstxt-app", "lib", "reader_set_routes_preview_by_path_and_degrades_to_main"),
        note="按 path 路由且不回落已断言；snippet 的 UI 显示",
    ),
}


# ---------------------------------------------------------------------------
# Module loading (read-only reuse of the runner and the checklist parser)
# ---------------------------------------------------------------------------

RUN_PY = Path(__file__).with_name("run.py")
CHECKLIST_WEB_PY = Path(__file__).with_name("checklist_web.py")


def _load_module(name: str, path: Path) -> Any:
    existing = sys.modules.get(name)
    if existing is not None:
        return existing
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise RuntimeError("cannot load " + str(path))
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module  # dataclass annotation lookup (see test_run.py)
    spec.loader.exec_module(module)
    return module


run = _load_module("suite_run", RUN_PY)
checklist_web = _load_module("suite_checklist_web", CHECKLIST_WEB_PY)


# ---------------------------------------------------------------------------
# Structure guards (no cargo, no files written: cheap RED surface)
# ---------------------------------------------------------------------------

TEST_FN = "#\\[test\\]\\s*\\n\\s*fn "


def is_retired(item: Any) -> bool:
    """Retired = struck through AND marked 作废 on the same line (see #241)."""
    return "作废" in item.text and "~~" in item.text


def _claim_errors(identity: str, claim: Claim) -> list[str]:
    errors: list[str] = []
    if claim.status not in STATUSES:
        return [identity + ": unknown status " + repr(claim.status)]
    if claim.status == AUTOMATED:
        if not claim.evidence:
            errors.append(identity + ": automated without evidence")
        if claim.reason is not None:
            errors.append(identity + ": automated must not carry an OPEN reason")
    elif claim.status == PARTIAL:
        if not claim.evidence:
            errors.append(identity + ": partial without evidence")
        if claim.reason not in REASONS:
            errors.append(identity + ": partial needs a typed reason")
        if not claim.note:
            errors.append(identity + ": partial must say what remains manual")
    elif claim.status == WRAPPER:
        if not claim.evidence:
            errors.append(identity + ": wrapper without evidence")
        if claim.reason != WRAPPED_REASON:
            errors.append(identity + ": wrapper needs the existing-test-wrapper reason")
        if not claim.wrapped_test:
            errors.append(identity + ": wrapper needs wrapped_test")
        if not claim.note:
            errors.append(identity + ": wrapper must say why it is not re-run here")
    elif claim.status == OPEN:
        if claim.reason not in REASONS:
            errors.append(identity + ": open needs a typed reason")
        if not claim.note:
            errors.append(identity + ": open must say why")
        if claim.evidence:
            errors.append(identity + ": open must not carry evidence")
    elif claim.status == RETIRED:
        if claim.evidence:
            errors.append(identity + ": retired must not carry evidence")
    elif claim.status == POINTER:
        if not claim.note:
            errors.append(identity + ": pointer needs a note")
        if claim.evidence:
            errors.append(identity + ": pointer must not carry evidence")
    return errors


def guard_mapping(checklist: Any) -> list[str]:
    """Mapping and checklist must agree item for item, in both directions."""
    errors: list[str] = []
    in_scope: dict[str, Any] = {}
    for letter in IN_SCOPE:
        if checklist.section(letter) is None:
            errors.append("checklist is missing section " + letter)
        for item in checklist.section_items(letter):
            in_scope[item.identity] = item
    missing = sorted(set(in_scope) - set(MAPPING), key=_identity_key)
    extra = sorted(set(MAPPING) - set(in_scope), key=_identity_key)
    for identity in missing:
        errors.append(identity + ": in scope but has no claim")
    for identity in extra:
        prefix = identity.split(".")[0]
        if prefix in OWNED_ELSEWHERE:
            errors.append(identity + ": section " + prefix + " belongs to #244")
        else:
            errors.append(identity + ": claim for an identity the checklist does not have")
    computed_retired = {i for i, item in in_scope.items() if is_retired(item)}
    claimed_retired = {i for i, c in MAPPING.items() if c.status == RETIRED}
    for identity in sorted(computed_retired - claimed_retired, key=_identity_key):
        errors.append(identity + ": retired line is not claimed as retired")
    for identity in sorted(claimed_retired - computed_retired, key=_identity_key):
        errors.append(identity + ": claimed retired but the line is live")
    for identity, claim in MAPPING.items():
        errors.extend(_claim_errors(identity, claim))
    return errors


def _identity_key(identity: str) -> tuple[str, int]:
    letter, _, ordinal = identity.partition(".")
    return letter, int(ordinal or 0)


def _cargo_sources(ref: TestRef) -> list[Path]:
    base = ROOT / CRATES[ref.package]
    if ref.target == "lib":
        return sorted((base / "src").rglob("*.rs"))
    return [base / "tests" / (ref.target + ".rs")]


def _file_gate(text: str) -> str | None:
    """Crate-wide gate written as '#![cfg(...)]' (e.g. tests/symlink_roots.rs)."""
    for line in text.splitlines()[:10]:
        stripped = line.strip()
        if stripped == "#![cfg(unix)]":
            return "#[cfg(unix)]"
        if stripped == "#![cfg(windows)]":
            return "#[cfg(windows)]"
    return None


def _check_cargo_ref(ref: TestRef) -> list[str]:
    pattern = re.compile(TEST_FN + re.escape(ref.name) + r"\b")
    for path in _cargo_sources(ref):
        if not path.is_file():
            continue
        text = path.read_text(encoding="utf-8")
        match = pattern.search(text)
        if match is None:
            continue
        preceding = [
            line.strip()
            for line in text[max(0, match.start() - 200) : match.start()].splitlines()
            if line.strip()
        ][-2:]
        gated = next((line for line in preceding if line.startswith("#[cfg(")), None)
        if gated is None:
            gated = _file_gate(text)
        where = str(path.relative_to(ROOT))
        if ref.platform == "any":
            if gated is not None:
                return [
                    where + "::" + ref.name + " is gated by " + gated + "; declare its platform"
                ]
            return []
        expected = "#[cfg(" + ref.platform + ")]"
        if gated != expected:
            return [
                where
                + "::"
                + ref.name
                + " is declared "
                + ref.platform
                + " but carries "
                + repr(gated)
            ]
        return []
    targets = ", ".join(str(p.relative_to(ROOT)) for p in _cargo_sources(ref))
    return ["cargo test " + ref.package + " / " + ref.target + "::" + ref.name + " not found in " + targets]


def _check_frontend_ref(ref: FrontendRef) -> list[str]:
    path = ROOT / "frontend" / "test" / (ref.file + ".test.ts")
    if not path.is_file():
        return ["frontend test file missing: " + str(path.relative_to(ROOT))]
    needle = 'test("' + ref.name + '"'
    if needle not in path.read_text(encoding="utf-8"):
        return [str(path.relative_to(ROOT)) + ": no node:test case " + repr(ref.name)]
    return []


def _executed_keys() -> set[tuple[str, str, str]]:
    """Tests this command actually executes (the required names of its groups)."""
    return {
        (group.package, group.target, name)
        for group in CARGO_GROUPS
        for name in group.required
    }


def guard_evidence() -> list[str]:
    """Every referenced test exists, is platform-honest, and every executed
    test is claimed by at least one item. A wrapper is existence-checked but
    never counted as evidence this command executed."""
    errors: list[str] = []
    claimed_names: set[tuple[str, str, str]] = set()
    executed = _executed_keys()
    for identity, claim in MAPPING.items():
        for ref in claim.evidence:
            if isinstance(ref, TestRef):
                errors.extend(identity + ": " + e for e in _check_cargo_ref(ref))
                key = (ref.package, ref.target, ref.name)
                # A wrapper's non-executed refs must not satisfy the
                # "every executed test is claimed" check below.
                if claim.status != WRAPPER or key in executed:
                    claimed_names.add(key)
            elif isinstance(ref, FrontendRef):
                errors.extend(identity + ": " + e for e in _check_frontend_ref(ref))
            elif isinstance(ref, ProbeRef):
                if ref.name not in PROBE_NAMES:
                    errors.append(identity + ": unknown probe " + repr(ref.name))
            else:
                errors.append(identity + ": unsupported evidence reference " + repr(ref))
        if claim.status == WRAPPER:
            refs = [r for r in claim.evidence if isinstance(r, TestRef)]
            if not refs:
                errors.append(identity + ": wrapper has no cargo test reference")
            else:
                keys = {(r.package, r.target, r.name) for r in refs}
                if keys <= executed:
                    errors.append(
                        identity + ": all wrapper evidence is executed by this command; mark it automated"
                    )
                if claim.wrapped_test and (
                    claim.wrapped_test not in {r.target for r in refs}
                    and not any(claim.wrapped_test in r.name for r in refs)
                ):
                    errors.append(identity + ": wrapped_test matches no referenced test")
        elif claim.wrapped_test is not None:
            errors.append(identity + ": wrapped_test is only allowed on a wrapper claim")
    for group in CARGO_GROUPS:
        for name in group.required:
            key = (group.package, group.target, name)
            if key not in claimed_names:
                errors.append(
                    group.key + ": executes " + name + " but no checklist item claims it"
                )
            platform = _platform_of(group.package, group.target, name)
            if platform != "any":
                errors.append(
                    group.key + ": cannot require platform-gated test " + name + " (" + platform + ")"
                )
    return errors


def _platform_of(package: str, target: str, name: str) -> str:
    pattern = re.compile(TEST_FN + re.escape(name) + r"\b")
    for path in _cargo_sources(TestRef(package, target, name)):
        if not path.is_file():
            continue
        text = path.read_text(encoding="utf-8")
        match = pattern.search(text)
        if match is None:
            continue
        preceding = [
            line.strip()
            for line in text[max(0, match.start() - 200) : match.start()].splitlines()
            if line.strip()
        ][-2:]
        for line in preceding:
            if line == "#[cfg(windows)]":
                return "windows"
            if line == "#[cfg(unix)]":
                return "unix"
        gate = _file_gate(text)
        if gate == "#[cfg(windows)]":
            return "windows"
        if gate == "#[cfg(unix)]":
            return "unix"
        return "any"
    return "missing"


# ---------------------------------------------------------------------------
# Executed probes
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class CargoGroup:
    key: str
    package: str
    target: str
    filters: tuple[str, ...]
    required: tuple[str, ...]
    purpose: str


CARGO_GROUPS: tuple[CargoGroup, ...] = (
    CargoGroup(
        "incremental_scan",
        "rstxt-service",
        "scan",
        ("",),
        (
            "second_scan_skips_unchanged",
            "modified_file_is_reindexed",
            "deleted_file_is_swept",
            "file_turned_binary_loses_index_entry_but_is_recorded_failed",
            "first_time_failure_is_recorded_and_not_retried_every_pass",
            "repaired_file_clears_its_failure_row",
        ),
        "增量判据：未变跳过 / 改动重建 / 删除清扫 / 失败与修复行",
    ),
    CargoGroup(
        "unindexed_ledger",
        "rstxt-service",
        "unindexed_groups",
        ("",),
        (
            "one_scan_fills_exactly_the_five_groups_and_keeps_the_ledgers_disjoint",
            "a_rescan_that_changes_nothing_leaves_every_group_where_it_was",
        ),
        "失败账本互斥：五组计数互不串账、两本账同一 path 不出现在两侧",
    ),
    CargoGroup(
        "coverage_ledger",
        "rstxt-service",
        "coverage_report",
        ("",),
        (
            "unsupported_formats_roll_up_per_extension_and_drill_down_to_the_same_files",
            "an_encrypted_office_file_is_a_failure_row_in_its_own_group_not_a_coverage_row",
            "a_file_that_stops_being_unsupported_leaves_the_coverage_ledger",
        ),
        "不支持账本：按扩展名聚合、下钻行数一致、加密不混入覆盖率账",
    ),
    CargoGroup(
        "local_index",
        "rstxt-service",
        "lib",
        # The self-exclusion test has no "local" in its name, so the "local"
        # substring filter alone never reaches it. A second, exact-name filter
        # runs that one test precisely (lib targets cannot use libtest --exact
        # without module paths; see _cargo_test_argv).
        ("local", "self_index_stays_excluded_with_hidden_scanning_off"),
        (
            "local_index_built_in_place_and_main_library_unchanged",
            "unwritable_local_root_is_skipped_and_main_library_starts",
            "start_in_rejects_invalid_local_root_before_creating_anything",
            "failure_reports_merge_across_main_and_local_registries",
            "local_root_content_never_enters_global_library",
            "skipped_local_root_never_falls_back_to_global",
            "deleting_local_root_clears_rows_in_both_libraries",
            "stale_global_rows_for_local_root_are_swept_on_upgrade",
            # V.2 / Y.7 are automated: these three refs must be really executed
            # here, not just existence-checked (the two "local" ones run under
            # the "local" filter, the self-exclusion one under its own filter).
            "self_index_stays_excluded_with_hidden_scanning_off",
            "local_index_dir_is_pruned_even_with_hidden_scanning_on",
            "admit_ignores_local_index_files_when_hidden_scanning_is_off",
        ),
        "就地库隔离根：就地建库、只读跳过不回退、跨库账本合并与清扫",
    ),
    CargoGroup(
        "root_gate",
        "rstxt-service",
        "lib",
        ("validate", "golden", "old_config", "malformed", "save_refuses"),
        (
            "validate_rejects_nested_roots",
            "validate_names_ancestor_first_regardless_of_config_order",
            "validate_accepts_disjoint_roots",
            "validate_accepts_equal_local_and_include_root",
            "validate_rejects_local_root_outside_include_roots",
            "save_refuses_invalid_subset_without_writing_file",
            "golden_fixture_service_load_pairs_roots_and_dirs_without_rewriting",
            "old_config_loads_without_local_index_roots",
            "malformed_config_is_an_error_on_both_sides",
        ),
        "配置闸门：嵌套拒绝、相等合法、坏配置报错、旧配置宽松读取",
    ),
    CargoGroup(
        "multi_library",
        "rstxt-core",
        "lib",
        ("multi_",),
        (
            "multi_search_disjoint_libraries_sum_totals_and_keep_paths_unique",
            "multi_search_with_one_reader_equals_the_single_library_path",
            "multi_single_reader_fast_path_is_identical_to_single_search_in_both_modes",
            "multi_search_applies_the_window_after_the_merge",
            "multi_search_total_is_a_window_independent_sum_of_disjoint_libraries",
            "multi_disjoint_fast_path_matches_legacy_full_merge_in_both_modes",
            "multi_disjoint_total_is_sum_of_distinct_counts_for_unequal_libraries",
            "multi_search_fuzzy_mode_uses_bounded_topdocs_and_keeps_sum_total",
            "multi_guard_truncated_read_matches_legacy_full_merge_in_both_modes",
        ),
        "跨库快路：合并窗口、total 求和、护栏截断与旧全量合并逐字段一致",
    ),
)

TEST_LINE = re.compile(r"^test (\S+) \.\.\. (ok|FAILED|ignored)$")


def _tail(text: str, lines: int = 8) -> str:
    return "\n".join((text or "").splitlines()[-lines:])


def _cargo_test_argv(group: CargoGroup, filter_: str) -> list[str]:
    """Integration targets run exactly the claimed tests (libtest --exact), so
    an unrelated flaky test in the same file cannot redden this ledger; lib
    targets use a substring filter because --exact would need module paths."""
    argv = ["cargo", "test", "--offline", "-p", group.package]
    if group.target == "lib":
        argv.append("--lib")
        if filter_:
            argv += ["--", filter_]
    else:
        argv += ["--test", group.target, "--", "--exact", *group.required]
    return argv


def run_cargo_group(group: CargoGroup, env: dict[str, str]) -> dict[str, Any]:
    seen: dict[str, str] = {}
    runs: list[dict[str, Any]] = []
    timed_out = False
    filters: tuple[str, ...] = group.filters if group.target == "lib" else ("",)
    for filter_ in filters:
        argv = _cargo_test_argv(group, filter_)
        try:
            proc = subprocess.run(
                argv, cwd=ROOT, env=env, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=SECONDS
            )
        except subprocess.TimeoutExpired:
            timed_out = True
            runs.append({"argv": " ".join(argv), "exit": None, "tail": "timeout"})
            continue
        for line in proc.stdout.splitlines():
            match = TEST_LINE.match(line.strip())
            if match is not None:
                seen[match.group(1).rsplit("::", 1)[-1]] = match.group(2)
        runs.append(
            {
                "argv": " ".join(argv),
                "exit": proc.returncode,
                "tail": _tail(proc.stderr or proc.stdout) if proc.returncode != 0 else "",
            }
        )
    missing = [name for name in group.required if name not in seen]
    failed = [name for name in group.required if seen.get(name) != "ok"]
    exits = [run["exit"] for run in runs]
    ok = not timed_out and not missing and not failed and all(code == 0 for code in exits)
    detail = "ok" if ok else "; ".join(
        part
        for part in (
            "timeout" if timed_out else "",
            ("missing: " + ", ".join(missing)) if missing else "",
            ("not ok: " + ", ".join(failed)) if failed else "",
            ("exit " + repr(exits)) if not all(code == 0 for code in exits) else "",
        )
        if part
    )
    return {
        "key": group.key,
        "purpose": group.purpose,
        "ok": ok,
        "detail": detail,
        "required": len(group.required),
        "observed_ok": sum(1 for name in group.required if seen.get(name) == "ok"),
        "runs": runs,
    }


BENCH_ROW = re.compile(
    r"locals=(\d+) readers=(\d+) \| query=(\w+) \| runs=(\d+)[^\n]*per_run_ms=\[([^\]]*)\] \| "
    r"min_ms=(\d+) median_ms=(\d+) \| hits=(\d+) total=(\d+) lower_bound=(true|false)"
)
BENCH_DOCS_FIELD = re.compile(r"docs_per_lib=(\d+)")


def parse_bench_rows(stdout: str) -> list[dict[str, Any]]:
    """Parse the bench's observable report lines; unknown lines are ignored."""
    rows: list[dict[str, Any]] = []
    for line in stdout.splitlines():
        match = BENCH_ROW.search(line)
        if match is None:
            continue
        docs_field = BENCH_DOCS_FIELD.search(line)
        assert docs_field is not None, "bench line without docs_per_lib: " + line
        rows.append(
            {
                "line": line.strip(),
                "docs": int(docs_field.group(1)),
                "locals": int(match.group(1)),
                "readers": int(match.group(2)),
                "query": match.group(3),
                "runs": int(match.group(4)),
                "per_run": [v for v in match.group(5).replace(" ", "").split(",") if v],
                "min_ms": int(match.group(6)),
                "median_ms": int(match.group(7)),
                "hits": int(match.group(8)),
                "total": int(match.group(9)),
                "lower_bound": match.group(10) == "true",
            }
        )
    return rows


def assert_bench_rows(
    rows: Sequence[dict[str, Any]],
    *,
    docs: int = BENCH_DOCS,
    locals_spec: str = BENCH_LOCALS,
    runs: int = BENCH_RUNS,
    hit_window: int = BENCH_HIT_WINDOW,
) -> dict[str, bool]:
    """The cross-library fast path must keep its observable identities.

    wide total == docs x readers, narrow total == readers, the caller's window
    is honoured, and no tiny corpus may report a lower bound. Timing is only
    sanity-checked (counts and ordering) - it is never compared to a baseline
    here; that comparison stays a human item.
    """
    expected_locals = [int(value) for value in locals_spec.split(",")]
    assert len(rows) == len(expected_locals) * 2, (
        "bench emitted " + repr(len(rows)) + " rows for locals " + locals_spec
    )
    for row in rows:
        line = row.get("line", "")
        assert row["readers"] == row["locals"] + 1, "readers != locals + 1: " + line
        assert row["docs"] == docs, "docs_per_lib drifted: " + line
        assert len(row["per_run"]) == runs, "per_run_ms count != runs: " + line
        assert row["min_ms"] <= row["median_ms"], "min_ms > median_ms: " + line
        if row["query"] == "wide":
            assert row["total"] == row["docs"] * row["readers"], (
                "wide total must equal docs x readers: " + line
            )
            assert not row["lower_bound"], "tiny corpus must not report a lower bound: " + line
        else:
            assert row["total"] == row["readers"], "narrow total must be one per library: " + line
        assert row["hits"] == min(hit_window, row["total"]), (
            "hit window must be the caller limit: " + line
        )
    return {
        "wide_ok": all(
            row["total"] == row["docs"] * row["readers"] for row in rows if row["query"] == "wide"
        ),
        "narrow_ok": all(row["total"] == row["readers"] for row in rows if row["query"] == "narrow"),
    }


def probe_bench() -> dict[str, Any]:
    base = [
        "cargo",
        "run",
        "--offline",
        "-q",
        "-p",
        "rstxt-core",
        "--example",
        "multilib_bench",
        "--",
    ]
    self_check = subprocess.run(
        base + ["--self-check"], cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=SECONDS
    )
    assert self_check.returncode == 0, "bench --self-check failed: " + _tail(
        self_check.stderr or self_check.stdout
    )
    sweep = base + [
        "--locals",
        BENCH_LOCALS,
        "--query",
        "both",
        "--mode",
        "precise",
        "--docs",
        str(BENCH_DOCS),
        "--runs",
        str(BENCH_RUNS),
    ]
    proc = subprocess.run(sweep, cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=SECONDS)
    assert proc.returncode == 0, "bench sweep failed: " + _tail(proc.stderr or proc.stdout)
    rows = parse_bench_rows(proc.stdout)
    verdict = assert_bench_rows(rows)
    return {
        "name": "bench",
        "ok": self_check.returncode == 0,
        "detail": "self-check ok; " + str(len(rows)) + " sweep rows verified",
        "artifacts": {
            "self_check": self_check.returncode == 0,
            "rows": len(rows),
            "locals": BENCH_LOCALS,
            "docs_per_lib": BENCH_DOCS,
            "runs": BENCH_RUNS,
            "wide_total_matches_docs_x_readers": verdict["wide_ok"],
            "narrow_total_matches_readers": verdict["narrow_ok"],
        },
    }


QUERY_DEGRADED = "suite隔离甲"
MALFORMED_CONFIG = 'include_roots = [\n  "unterminated\n'


def _binary(name: str) -> Path:
    suffix = ".exe" if os.name == "nt" else ""
    return ROOT / "target" / "debug" / (name + suffix)


def assert_degraded_artifacts(artifacts: dict[str, Any]) -> None:
    """A malformed config must degrade, and degrade read-only.

    Every field here is computed from the run (command response, config bytes,
    DataDir digest); nothing is a constant copied from the expectation.
    """
    assert artifacts["exit_code"] == 0, "agent search exited " + repr(artifacts["exit_code"])
    assert artifacts["search_total"] == 1, "degraded search total " + repr(artifacts["search_total"])
    assert artifacts["hit_is_seeded_alpha"], "degraded search did not hit the seeded file"
    assert artifacts["malformed_config_preserved"], "agent rewrote the malformed config.toml"
    assert artifacts["data_dir_unchanged"], (
        "agent wrote into the DataDir: "
        + str(artifacts.get("data_dir_before"))
        + " -> "
        + str(artifacts.get("data_dir_after"))
    )
    assert artifacts["data_dir_log_absent"], "agent created logs/data-dir.log"


def probe_agent_degraded(data_dir: Path, env: dict[str, str]) -> dict[str, Any]:
    """AL.2 for the backend half: a malformed config.toml must leave the
    read-only agent searching the main library, writing nothing at all."""
    for argv in (
        ["cargo", "build", "--offline", "-q", "-p", "rstxt-agent"],
        [
            "cargo",
            "build",
            "--offline",
            "-q",
            "-p",
            "rstxt-service",
            "--example",
            "suite_datadir_isolation",
        ],
    ):
        proc = subprocess.run(argv, cwd=ROOT, env=os.environ.copy(), capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=SECONDS)
        assert proc.returncode == 0, "build failed (" + " ".join(argv) + "): " + _tail(proc.stderr)

    example = ROOT / "target" / "debug" / "examples" / ("suite_datadir_isolation" + (".exe" if os.name == "nt" else ""))
    seed = subprocess.run(
        [str(example)], cwd=ROOT, env=env, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=SECONDS
    )
    assert seed.returncode == 0, "seed example failed: " + _tail(seed.stderr or seed.stdout)

    alpha = data_dir / "corpus" / "alpha.txt"
    assert alpha.is_file(), "seed corpus missing: " + str(alpha)
    config = data_dir / "config.toml"
    config.write_text(MALFORMED_CONFIG, encoding="utf-8")
    config_before = config.read_bytes()
    before = run.snapshot_tree(data_dir)

    agent = _binary("rstxt-agent")
    proc = subprocess.run(
        [str(agent), "search", QUERY_DEGRADED, "--mode", "precise"],
        cwd=ROOT,
        env=env,
        capture_output=True,
        text=True, encoding="utf-8", errors="replace",
        timeout=SECONDS,
    )
    assert proc.returncode == 0, "agent search failed: " + _tail(proc.stderr or proc.stdout)
    payload = json.loads(proc.stdout)
    after = run.snapshot_tree(data_dir)
    log = data_dir / "logs" / "data-dir.log"

    hits = payload.get("hits") or []
    hit_path = str(hits[0].get("path")) if hits else None
    artifacts = {
        "exit_code": proc.returncode,
        "search_total": payload.get("total"),
        "search_hits": len(hits),
        "hit_is_seeded_alpha": hit_path == str(alpha),
        "malformed_config_preserved": config.read_bytes() == config_before,
        "data_dir_unchanged": before == after,
        "data_dir_log_absent": not log.exists(),
        "data_dir_before": before,
        "data_dir_after": after,
        "config_before_bytes": len(config_before),
    }
    assert_degraded_artifacts(artifacts)
    return {
        "name": "agent_degraded",
        "ok": True,
        "detail": "malformed config -> single-library search, zero writes",
        "artifacts": artifacts,
    }


# ---------------------------------------------------------------------------
# Report assembly
# ---------------------------------------------------------------------------


def _clean_headline(item: Any) -> str:
    text = item.headline.replace("**", "").replace("~~", "").strip()
    return text if len(text) <= 200 else text[:199] + "…"


def _evidence_labels(claim: Claim) -> list[str]:
    labels: list[str] = []
    executed = _executed_keys()
    for ref in claim.evidence:
        if isinstance(ref, TestRef):
            target = "--lib" if ref.target == "lib" else "--test " + ref.target
            label = "cargo test -p " + ref.package + " " + target + " -- " + ref.name
            if ref.platform != "any":
                label += " [" + ref.platform + "-only]"
            if claim.status == WRAPPER and (ref.package, ref.target, ref.name) not in executed:
                label += " [existing wrapper: not re-run here]"
            labels.append(label)
        elif isinstance(ref, FrontendRef):
            labels.append(
                "node --test frontend/test/" + ref.file + ".test.ts :: " + ref.name
            )
        elif isinstance(ref, ProbeRef):
            labels.append("probe:" + ref.name)
    return labels


def _section_record(letter: str, checklist: Any) -> dict[str, Any]:
    section = checklist.section(letter)
    items: list[dict[str, Any]] = []
    counts = {status: 0 for status in STATUSES}
    counts["unmapped"] = 0
    for item in checklist.section_items(letter):
        claim = MAPPING.get(item.identity)
        if claim is None:
            # Only reachable while a guard is red; the item is still reported,
            # never silently dropped from the ledger.
            counts["unmapped"] += 1
            items.append(
                {
                    "identity": item.identity,
                    "headline": _clean_headline(item),
                    "checked": item.checked,
                    "status": "unmapped",
                    "reason": None,
                    "reason_label": None,
                    "note": "no claim in the ledger",
                    "evidence": [],
                    "evidence_kind": NO_EVIDENCE,
                    "wrapped_test": None,
                }
            )
            continue
        counts[claim.status] += 1
        items.append(
            {
                "identity": item.identity,
                "headline": _clean_headline(item),
                "checked": item.checked,
                "status": claim.status,
                "reason": claim.reason,
                "reason_label": REASONS.get(claim.reason or ""),
                "note": claim.note,
                "evidence": _evidence_labels(claim),
                "evidence_kind": EVIDENCE_KIND[claim.status],
                "wrapped_test": claim.wrapped_test,
            }
        )
    counts["items"] = len(items)
    return {
        "letter": letter,
        "title": section.title if section is not None else None,
        "note": SECTION_NOTES.get(letter, ""),
        "summary": counts,
        "items": items,
    }


def _summary(sections: Sequence[dict[str, Any]]) -> dict[str, Any]:
    counts = {status: 0 for status in STATUSES}
    counts["unmapped"] = 0
    reasons: dict[str, int] = {}
    items = 0
    for section in sections:
        items += section["summary"]["items"]
        for status in STATUSES:
            counts[status] += section["summary"][status]
        counts["unmapped"] += section["summary"].get("unmapped", 0)
        for item in section["items"]:
            if item["status"] in (PARTIAL, OPEN) and item["reason"]:
                reasons[item["reason"]] = reasons.get(item["reason"], 0) + 1
    return {
        "sections": len(sections),
        "items": items,
        **counts,
        "backend_asserted": counts[AUTOMATED] + counts[PARTIAL],
        # A wrapper is an existing gate's assertion, not an assertion executed
        # by this command, so it is not backend_asserted here.
        "wrappers": counts[WRAPPER],
        "without_backend_assertion": (
            counts[OPEN] + counts[POINTER] + counts[RETIRED] + counts[WRAPPER]
        ),
        "sections_with_backend_assertion": sum(
            1
            for section in sections
            if any(item["status"] in (AUTOMATED, PARTIAL) for item in section["items"])
        ),
        # Sections with no backend evidence still satisfy the ticket: every item
        # there carries an explicit typed OPEN reason. Listed, never hidden.
        "sections_open_only": [
            section["letter"]
            for section in sections
            if section["items"]
            and not any(item["status"] in (AUTOMATED, PARTIAL) for item in section["items"])
        ],
        "sections_without_items": [section["letter"] for section in sections if not section["items"]],
        "open_reasons": reasons,
    }


def _wrapper_records(sections: Sequence[dict[str, Any]]) -> list[dict[str, Any]]:
    """Every wrapper, in ledger order: who it is, what it wraps, why not here."""
    records: list[dict[str, Any]] = []
    executed = _executed_keys()
    for section in sections:
        for item in section["items"]:
            if item["status"] != WRAPPER:
                continue
            claim = MAPPING[item["identity"]]
            wrapped_tests = [
                {
                    "package": ref.package,
                    "target": ref.target,
                    "name": ref.name,
                    "executed_here": (ref.package, ref.target, ref.name) in executed,
                }
                for ref in claim.evidence
                if isinstance(ref, TestRef)
            ]
            records.append(
                {
                    "identity": item["identity"],
                    "headline": item["headline"],
                    "evidence_kind": EXISTING_WRAPPER,
                    "wrapped_test": claim.wrapped_test,
                    "wrapped_tests": wrapped_tests,
                    "executor_gate": WRAPPED_GATE,
                    "reason": claim.reason,
                    "reason_label": REASONS.get(claim.reason or ""),
                    "why_not_run_here": claim.note,
                }
            )
    return records


def render_text(report: dict[str, Any]) -> str:
    """Human-readable rendering of the same report, including all wrappers."""
    summary = report["summary"]
    lines = [
        "后端覆盖报告（" + report["schema"] + "）",
        "清单：" + report["checklist"] + " · 范围：" + ", ".join(report["scope"]),
        "状态：" + report["status"] + " · 生成：" + report["timestamp"],
        "",
        "条目 " + str(summary["items"])
        + "：automated " + str(summary[AUTOMATED])
        + " / wrapper " + str(summary[WRAPPER])
        + " / partial " + str(summary[PARTIAL])
        + " / open " + str(summary[OPEN])
        + " / retired " + str(summary[RETIRED])
        + " / pointer " + str(summary[POINTER]),
        "",
        "## 现有测试包装（wrappers）— 既有闸门执行，本命令只验存在、不重跑",
    ]
    wrappers = report["wrappers"]
    if not wrappers:
        lines.append("  （无）")
    for wrapper in wrappers:
        lines.append(
            "  - " + wrapper["identity"]
            + ": wrapped_test=" + str(wrapper["wrapped_test"])
            + " [" + wrapper["evidence_kind"] + "]"
        )
        lines.append(
            "    包裹测试："
            + ", ".join(t["target"] + "::" + t["name"] for t in wrapper["wrapped_tests"])
        )
        lines.append("    执行闸门：" + wrapper["executor_gate"])
        lines.append("    为何不在此处重跑：" + wrapper["why_not_run_here"])
    lines.append("")
    return "\n".join(lines)


def _probe_failures(probes: dict[str, Any]) -> list[str]:
    failures: list[str] = []
    groups = probes.get("cargo_groups")
    if isinstance(groups, list):
        for group in groups:
            if group.get("ok") is not True:
                failures.append(group.get("key") + ": " + str(group.get("detail")))
    for name in ("bench", "agent_degraded"):
        probe = probes.get(name)
        if isinstance(probe, dict) and probe.get("ok") is not True:
            failures.append(name + ": " + str(probe.get("detail")))
    return failures


def build_report(
    *,
    checklist: Any,
    data_dir: Path,
    real_home: Path,
    watched: Sequence[Path],
    before: str,
    after: str,
    errors: Sequence[str],
    probes: dict[str, Any],
    kept_at: str | None,
) -> dict[str, Any]:
    sections = [_section_record(letter, checklist) for letter in IN_SCOPE]
    unchanged = before == after
    failures = list(errors)
    if not unchanged:
        failures.append("real DataDir changed during the run")
    failures.extend(_probe_failures(probes))
    passed = not failures
    return {
        "schema": SCHEMA,
        "command": " ".join(sys.argv),
        "cwd": str(ROOT),
        "checklist": str(CHECKLIST_PATH.relative_to(ROOT)),
        "scope": list(IN_SCOPE),
        "owned_elsewhere": list(OWNED_ELSEWHERE),
        "data_dir": str(data_dir),
        "real_data_dir": {
            "path": str(real_home),
            "watched": [str(path) for path in watched],
            "before": before,
            "after": after,
            "unchanged": unchanged,
        },
        "summary": _summary(sections),
        "wrappers": _wrapper_records(sections),
        "guards": {
            "items_checked": sum(len(section["items"]) for section in sections),
            "errors": list(errors),
        },
        "sections": sections,
        "probes": probes,
        "status": "pass" if passed else "fail",
        "reason": None if passed else "; ".join(failures[:6]),
        "kept_at": kept_at,
        "timestamp": datetime.now(timezone.utc).isoformat(timespec="seconds"),
    }


# ---------------------------------------------------------------------------
# Entry point
# ---------------------------------------------------------------------------


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Backend coverage ledger for checklist sections A-H / V-Y / AH-AN"
    )
    parser.add_argument(
        "--structure-only",
        action="store_true",
        help="run only the mapping/evidence guards (no cargo, no probes)",
    )
    parser.add_argument("--data-dir", help="use this dir as RSTXT_HOME instead of a fresh temp dir")
    parser.add_argument("--real-home", help="treat this path as the real DataDir (forensics only)")
    parser.add_argument("--keep", action="store_true", help="keep the DataDir even on pass")
    parser.add_argument(
        "--text",
        action="store_true",
        help="print the human-readable report (with the wrappers section) instead of JSON",
    )
    args = parser.parse_args()

    owns_dir = args.data_dir is None
    if args.data_dir:
        data_dir = Path(args.data_dir)
        data_dir.mkdir(parents=True, exist_ok=True)
    else:
        data_dir = Path(tempfile.mkdtemp(prefix="rstxt-suite-backend-"))

    # Capture the caller's RSTXT_HOME before overriding it for the probes: it is
    # the real DataDir when the caller keeps one at a custom path.
    caller_rstxt_home = os.environ.get("RSTXT_HOME")
    real_home, watched = run.resolve_real_home(args.real_home, caller_rstxt_home)
    before = run.digest_watched(watched)

    checklist = checklist_web.load_checklist(CHECKLIST_PATH)
    errors = guard_mapping(checklist) + guard_evidence()

    probes: dict[str, Any] = {}
    if args.structure_only:
        probes["skipped"] = "structure-only"
    elif errors:
        probes["skipped"] = "structure guards failed"
    else:
        env = os.environ.copy()
        env["RSTXT_HOME"] = str(data_dir)
        # Cargo tests own their temp dirs; handing them RSTXT_HOME would let a
        # test write into the probe DataDir behind this ledger's back.
        cargo_env = {key: value for key, value in env.items() if key != "RSTXT_HOME"}
        probes["cargo_groups"] = [run_cargo_group(group, cargo_env) for group in CARGO_GROUPS]
        for name, probe in (
            ("bench", lambda: probe_bench()),
            ("agent_degraded", lambda: probe_agent_degraded(data_dir, env)),
        ):
            try:
                probes[name] = probe()
            except Exception as exc:  # noqa: BLE001 - report, never crash the ledger
                probes[name] = {"name": name, "ok": False, "detail": str(exc), "artifacts": {}}

    after = run.digest_watched(watched)
    unchanged = before == after
    provisional = build_report(
        checklist=checklist,
        data_dir=data_dir,
        real_home=real_home,
        watched=watched,
        before=before,
        after=after,
        errors=errors,
        probes=probes,
        kept_at=None,
    )
    passed = provisional["status"] == "pass"
    kept_at: str | None = None
    if not passed or args.keep:
        kept_at = str(data_dir)
    elif owns_dir:
        shutil.rmtree(data_dir, ignore_errors=True)
    provisional["kept_at"] = kept_at
    if args.text:
        print(render_text(provisional), end="")
    else:
        print(json.dumps(provisional, ensure_ascii=False, indent=2))
    if not unchanged:
        print("real DataDir changed during the run", file=sys.stderr)
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
