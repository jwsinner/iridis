#!/usr/bin/env escript
%%! +D
%% Reproducer: OTP 28 emulator abort when loading code compiled with beam_debug_info
%% while the native debugger is enabled (+D).
%%
%%   escript otp28_dbg_literal_abort.escript
%%
%% Expected: "load: {module,'Elixir.Q5'}" (as without +D, and as on OTP 29.2).
%% (Only loading is tested: calling text/1 would need Elixir's Enum on the code path.)
%% Actual on OTP 28.5.0.10:
%%   beam/beam_file.c:1496:beamfile_get_literal(): Internal error: illegal literal index
%%   (emulator aborts, exit status 134)
%%
%% The forms below are the Erlang abstract code the Elixir 1.20.5 compiler produces for
%% the module in the comment at the end of this file (from its debug_info chunk, erlang_v1
%% backend, with the -file, -compile and -spec attributes removed). No Elixir is needed to
%% run this script.
-mode(compile).

main(_) ->
    io:format("OTP ~s, debugger supported: ~p~n",
              [erlang:system_info(otp_release), erl_debugger:supported()]),
    {ok, M, Bin} = compile:forms(forms(), [beam_debug_info, binary, return_errors]),
    io:format("compiled ~p (~p bytes)~n", [M, byte_size(Bin)]),
    io:format("load: ~p~n", [code:load_binary(M, "repro.beam", Bin)]).

forms() ->
[{attribute,1,module,'Elixir.Q5'},
 {attribute,1,export,[{'__info__',1},{text,1}]},
 {function,0,'__info__',1,
  [{clause,0,[{atom,0,module}],[],[{atom,0,'Elixir.Q5'}]},
   {clause,0,
    [{atom,0,functions}],
    [],
    [{cons,0,{tuple,0,[{atom,0,text},{integer,0,1}]},{nil,0}}]},
   {clause,0,[{atom,0,macros}],[],[{nil,0}]},
   {clause,0,[{atom,0,struct}],[],[{atom,0,nil}]},
   {clause,0,
    [{atom,0,exports_md5}],
    [],
    [{bin,0,
      [{bin_element,0,
        {string,0,[121,113,10,104,88,82,155,57,47,220,201,124,68,146,213,135]},
        default,default}]}]},
   {clause,0,
    [{match,0,{var,0,'Key'},{atom,0,attributes}}],
    [],
    [{call,0,
      {remote,0,{atom,0,erlang},{atom,0,get_module_info}},
      [{atom,0,'Elixir.Q5'},{var,0,'Key'}]}]},
   {clause,0,
    [{match,0,{var,0,'Key'},{atom,0,compile}}],
    [],
    [{call,0,
      {remote,0,{atom,0,erlang},{atom,0,get_module_info}},
      [{atom,0,'Elixir.Q5'},{var,0,'Key'}]}]},
   {clause,0,
    [{match,0,{var,0,'Key'},{atom,0,md5}}],
    [],
    [{call,0,
      {remote,0,{atom,0,erlang},{atom,0,get_module_info}},
      [{atom,0,'Elixir.Q5'},{var,0,'Key'}]}]},
   {clause,0,[{atom,0,deprecated}],[],[{nil,0}]}]},
 {function,
  {2,7},
  text,1,
  [{clause,
    {2,7},
    [{var,{2,12},'_n@1'}],
    [],
    [{call,
      {3,10},
      {remote,{3,10},{atom,{3,10},'Elixir.Enum'},{atom,{3,10},reduce}},
      [{call,3,
        {remote,3,{atom,3,'Elixir.Range'},{atom,3,new}},
        [{integer,3,1},{var,{3,20},'_n@1'}]},
       {bin,{3,23},[]},
       {'fun',
        {3,29},
        {clauses,
         [{clause,
           {3,39},
           [{var,{3,32},'_i@1'},{var,{3,35},'_acc@1'}],
           [],
           [{match,
             {4,12},
             {var,{4,7},'_line@1'},
             {bin,4,
              [{bin_element,4,{string,0,"row "},default,default},
               {bin_element,4,
                {'case',
                 [{generated,true},{location,4}],
                 {var,{4,21},'_i@1'},
                 [{clause,
                   [{generated,true},{location,4}],
                   [{var,[{generated,true},{location,4}],'_1'}],
                   [[{call,
                      [{generated,true},{location,4}],
                      {remote,
                       [{generated,true},{location,4}],
                       {atom,[{generated,true},{location,4}],erlang},
                       {atom,[{generated,true},{location,4}],is_binary}},
                      [{var,[{generated,true},{location,4}],'_1'}]}]],
                   [{var,[{generated,true},{location,4}],'_1'}]},
                  {clause,
                   [{generated,true},{location,4}],
                   [{var,[{generated,true},{location,4}],'_1'}],
                   [],
                   [{call,
                     [{generated,true},{location,4}],
                     {remote,
                      [{generated,true},{location,4}],
                      {atom,
                       [{generated,true},{location,4}],
                       'Elixir.String.Chars'},
                      {atom,[{generated,true},{location,4}],to_string}},
                     [{var,[{generated,true},{location,4}],'_1'}]}]}]},
                default,
                [binary]},
               {bin_element,4,{string,0,": "},default,default},
               {bin_element,4,
                {call,
                 {4,38},
                 {remote,
                  {4,38},
                  {atom,{4,38},erlang},
                  {atom,{4,38},integer_to_binary}},
                 [{op,{4,50},'*',{var,{4,48},'_i@1'},{var,{4,52},'_i@1'}}]},
                default,
                [binary]}]}},
            {bin,5,
             [{bin_element,5,{var,{5,7},'_acc@1'},default,[binary]},
              {bin_element,5,
               {var,{5,14},'_line@1'},
               default,
               [binary]}]}]}]}}]}]}]}].

%% Elixir source of the module:
%%
%%   defmodule Q5 do
%%     def text(n) do
%%       Enum.reduce(1..n, <<>>, fn i, acc ->
%%         line = "row #{i}: " <> Integer.to_string(i * i)
%%         acc <> line
%%       end)
%%     end
%%   end
