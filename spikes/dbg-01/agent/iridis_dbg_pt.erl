%% DBG-01 spike: identity parse transform. Elixir compiles through `v3_core` directly
%% (skipping the compiler's abstract-code passes, where beam_debug_info inserts its
%% `debug_line`s) unless a parse transform is given; naming one makes it take the full
%% `compile:noenv_forms` route, so `ERL_COMPILER_OPTIONS=[beam_debug_info,
%% {parse_transform,iridis_dbg_pt}]` gives Mix-compiled Elixir modules breakable lines.
-module(iridis_dbg_pt).
-export([parse_transform/2]).

parse_transform(Forms, _Options) -> Forms.
