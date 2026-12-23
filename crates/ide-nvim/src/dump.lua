-- Iridis: "Import from Neovim…" (V-02, ADR 0741). Reads the effective key mappings, the
-- leader and a few options of this Neovim, and writes them as JSON to $IRIDIS_NVIM_OUT.
--
-- It changes nothing: the only file it writes is that one. Run by Iridis as
--   nvim --headless -n -i NONE --cmd "lua dofile(vim.env.IRIDIS_NVIM_SCRIPT).pre()"
--        -c "lua dofile(vim.env.IRIDIS_NVIM_SCRIPT).post()"
-- `pre` runs before the config (it records Neovim's own default mappings), `post` after it.
-- Works on Neovim 0.9 and later. Every step is guarded: a failing step leaves its part out
-- and adds a note, and the script always ends with :qa!.

local M = {}
local S = rawget(_G, "__iridis_import")
if not S then
  S = { notes = {} }
  rawset(_G, "__iridis_import", S)
end

local MODES = { "n", "x", "s", "o", "i", "c", "t" }
local OPTIONS = {
  "number", "relativenumber", "tabstop", "shiftwidth", "softtabstop", "expandtab",
  "scrolloff", "sidescrolloff", "clipboard", "ignorecase", "smartcase", "hlsearch",
  "incsearch", "wrapscan", "wrap", "cursorline", "timeoutlen", "mouse", "signcolumn",
  "list", "spell", "undofile", "splitright", "splitbelow", "textwidth", "colorcolumn",
}
local BODY_LINES = 8
local BODY_CHARS = 600

local function note(s)
  S.notes[#S.notes + 1] = tostring(s):sub(1, 300)
end

local uv = vim.uv or vim.loop

local function each_map(get, f)
  for _, mode in ipairs(MODES) do
    local ok, list = pcall(get, mode)
    if ok and type(list) == "table" then
      for _, m in ipairs(list) do
        f(m)
      end
    end
  end
end

function M.pre()
  S.t0 = uv.hrtime()
  S.baseline = {}
  each_map(vim.api.nvim_get_keymap, function(m)
    S.baseline[m.mode .. "\0" .. m.lhs] = { rhs = m.rhs, cb = m.callback }
  end)
end

-- Where a Lua function was defined, and its first lines (to recognise `Snacks.picker.files()`).
local function fninfo(f)
  if type(f) ~= "function" then
    return nil
  end
  local ok, i = pcall(debug.getinfo, f, "S")
  if not ok or type(i) ~= "table" then
    return {}
  end
  local r = { source = i.source, line = i.linedefined, what = i.what }
  -- String upvalues name what a generic closure does (LazyVim.pick("files") keeps "files").
  local ups = {}
  for n = 1, 12 do
    local okn, name, val = pcall(debug.getupvalue, f, n)
    if not okn or name == nil then
      break
    end
    if type(val) == "string" and #val <= 80 and #ups < 6 then
      ups[#ups + 1] = val
    end
  end
  if #ups > 0 then
    r.upvalues = ups
  end
  local src = i.source
  if i.what == "Lua" and type(src) == "string" and src:sub(1, 1) == "@" and (i.linedefined or 0) > 0 then
    local fh = io.open(src:sub(2), "r")
    if fh then
      local last = math.min(i.lastlinedefined or i.linedefined, i.linedefined + BODY_LINES - 1)
      local n, lines = 0, {}
      for l in fh:lines() do
        n = n + 1
        if n >= i.linedefined then
          lines[#lines + 1] = l
        end
        if n >= last then
          break
        end
      end
      fh:close()
      r.body = table.concat(lines, "\n"):sub(1, BODY_CHARS)
    end
  end
  return r
end

local function str(v)
  if type(v) == "string" and v ~= "" then
    return v
  end
  return nil
end

local function entry(m, scope)
  local e = {
    mode = m.mode,
    lhs = m.lhs,
    rhs = str(m.rhs),
    desc = str(m.desc),
    noremap = m.noremap == 1,
    expr = m.expr == 1,
    scope = scope,
  }
  if m.callback then
    e.callback = fninfo(m.callback) or {}
  end
  if type(m.sid) == "number" and m.sid > 0 then
    local ok, si = pcall(vim.fn.getscriptinfo, { sid = m.sid })
    if ok and type(si) == "table" and si[1] then
      e.script = si[1].name
    end
  end
  if type(m.lnum) == "number" and m.lnum > 0 then
    e.lnum = m.lnum
  end
  local b = scope == "global" and S.baseline and S.baseline[m.mode .. "\0" .. m.lhs]
  if b and b.rhs == m.rhs and b.cb == m.callback then
    e.default = true
  end
  return e
end

local function global_maps(out)
  local seen = {}
  each_map(vim.api.nvim_get_keymap, function(m)
    local k = m.mode .. "\0" .. m.lhs
    if not seen[k] then
      seen[k] = true
      out[#out + 1] = entry(m, "global")
    end
  end)
end

local function buffer_maps(buf, scope, out)
  local seen = {}
  each_map(function(mode)
    return vim.api.nvim_buf_get_keymap(buf, mode)
  end, function(m)
    local k = m.mode .. "\0" .. m.lhs
    if not seen[k] then
      seen[k] = true
      out[#out + 1] = entry(m, scope)
    end
  end)
end

local function scratch()
  return vim.api.nvim_create_buf(false, true)
end

-- Buffer-local mappings a config makes when a language server attaches (kickstart's
-- LspAttach handler): an LspAttach event on a scratch buffer, with no client.
local function lsp_attach_maps(out)
  local buf = scratch()
  local ok, err = pcall(vim.api.nvim_exec_autocmds, "LspAttach", {
    buffer = buf,
    modeline = false,
    data = { client_id = -1 },
  })
  if not ok then
    note("LspAttach: " .. tostring(err))
  end
  buffer_maps(buf, "lsp", out)
end

-- gitsigns' on_attach mappings, on a scratch buffer.
local function gitsigns_maps(out)
  if package.loaded["lazy"] then
    local okc, Config = pcall(require, "lazy.core.config")
    if okc and Config.plugins and Config.plugins["gitsigns.nvim"] then
      pcall(function()
        require("lazy").load({ plugins = { "gitsigns.nvim" } })
      end)
    end
  end
  local ok, cfg = pcall(require, "gitsigns.config")
  if not ok or type(cfg) ~= "table" or type(cfg.config) ~= "table" then
    return
  end
  local on_attach = cfg.config.on_attach
  if type(on_attach) ~= "function" then
    return
  end
  local buf = scratch()
  local ok2, err = pcall(on_attach, buf)
  if not ok2 then
    note("gitsigns on_attach: " .. tostring(err))
  end
  buffer_maps(buf, "git", out)
end

-- lazy.nvim: the key specs of every enabled plugin (the real right-hand side behind
-- lazy-loading stubs) and LazyVim's LSP keys (`servers["*"].keys` of nvim-lspconfig).
local function lazy_info(out)
  local ok, Config = pcall(require, "lazy.core.config")
  if not ok or type(Config) ~= "table" or type(Config.plugins) ~= "table" then
    return nil
  end
  local plugins = {}
  for name, p in pairs(Config.plugins) do
    plugins[#plugins + 1] = name
    local h = type(p._) == "table" and type(p._.handlers) == "table" and p._.handlers.keys
    if type(h) == "table" then
      for _, k in pairs(h) do
        out.keys[#out.keys + 1] = {
          plugin = name,
          lhs = k.lhs,
          mode = k.mode,
          desc = str(k.desc),
          rhs = type(k.rhs) == "string" and k.rhs or nil,
          callback = fninfo(k.rhs),
          ft = type(k.ft) == "string" and { k.ft } or k.ft,
        }
      end
    end
  end
  table.sort(plugins)
  out.plugins = plugins
  local lsp = Config.plugins["nvim-lspconfig"]
  if lsp then
    local okv, opts = pcall(function()
      return require("lazy.core.plugin").values(lsp, "opts", false)
    end)
    if okv and type(opts) == "table" and type(opts.servers) == "table" then
      local okk, Keys = pcall(require, "lazy.core.handler.keys")
      for server, so in pairs(opts.servers) do
        if okk and type(so) == "table" and type(so.keys) == "table" then
          local okr, resolved = pcall(Keys.resolve, so.keys)
          if okr then
            for _, k in pairs(resolved) do
              out.lsp_keys[#out.lsp_keys + 1] = {
                plugin = "nvim-lspconfig",
                server = server,
                lhs = k.lhs,
                mode = k.mode,
                desc = str(k.desc),
                rhs = type(k.rhs) == "string" and k.rhs or nil,
                callback = fninfo(k.rhs),
              }
            end
          end
        end
      end
    end
  end
  return "lazy.nvim"
end

local function plugin_manager(out)
  local lazy = lazy_info(out)
  if lazy then
    return lazy
  end
  if vim.pack and type(vim.pack.get) == "function" then
    local ok, list = pcall(vim.pack.get)
    if ok and type(list) == "table" and #list > 0 then
      local names = {}
      for _, p in ipairs(list) do
        if type(p.spec) == "table" and p.spec.name then
          names[#names + 1] = p.spec.name
        end
      end
      table.sort(names)
      out.plugins = names
      return "vim.pack"
    end
  end
  if type(rawget(_G, "packer_plugins")) == "table" then
    local names = {}
    for name in pairs(rawget(_G, "packer_plugins")) do
      names[#names + 1] = name
    end
    table.sort(names)
    out.plugins = names
    return "packer"
  end
  return nil
end

local function messages()
  local ok, r = pcall(function()
    if vim.api.nvim_exec2 then
      return vim.api.nvim_exec2("messages", { output = true }).output
    end
    return vim.api.nvim_exec("messages", true)
  end)
  if not ok or type(r) ~= "string" then
    return nil
  end
  local lines = vim.split(r, "\n", { trimempty = true })
  local from = math.max(1, #lines - 19)
  local tail = {}
  for i = from, #lines do
    tail[#tail + 1] = lines[i]:sub(1, 300)
  end
  return tail
end

local function dump()
  local v = vim.version()
  local out = {
    format = 1,
    nvim = string.format("%d.%d.%d", v.major, v.minor, v.patch),
    leader = vim.g.mapleader,
    localleader = vim.g.maplocalleader,
    options = vim.empty_dict(),
    maps = {},
    keys = {},
    lsp_keys = {},
    plugins = {},
    paths = {
      config = vim.fn.stdpath("config"),
      data = vim.fn.stdpath("data"),
      state = vim.fn.stdpath("state"),
      cache = vim.fn.stdpath("cache"),
      runtime = vim.env.VIMRUNTIME,
      home = vim.env.HOME or vim.env.USERPROFILE,
    },
  }
  for _, name in ipairs(OPTIONS) do
    local ok, val = pcall(function()
      return vim.o[name]
    end)
    if ok and val ~= nil then
      out.options[name] = val
    end
  end
  local steps = {
    { "plugins", function() out.manager = plugin_manager(out) end },
    { "global mappings", function() global_maps(out.maps) end },
    { "LSP mappings", function() lsp_attach_maps(out.maps) end },
    { "gitsigns mappings", function() gitsigns_maps(out.maps) end },
  }
  for _, s in ipairs(steps) do
    local ok, err = pcall(s[2])
    if not ok then
      note(s[1] .. ": " .. tostring(err))
    end
  end
  out.messages = messages()
  out.notes = S.notes
  if S.t0 then
    out.elapsed_ms = math.floor((uv.hrtime() - S.t0) / 1e6)
  end
  return out
end

local function write(out)
  local path = vim.env.IRIDIS_NVIM_OUT
  if not path or path == "" then
    return
  end
  local ok, text = pcall(vim.json.encode, out)
  if not ok then
    text = vim.json.encode({ format = 1, error = "encode: " .. tostring(text) })
  end
  local tmp = path .. ".tmp"
  local fh = io.open(tmp, "w")
  if fh then
    fh:write(text)
    fh:close()
    os.rename(tmp, path)
  end
end

local function finish()
  local ok, out = pcall(dump)
  if not ok then
    out = { format = 1, error = tostring(out), notes = S.notes }
  end
  pcall(write, out)
  vim.cmd("qa!")
end

-- After the config: act as if a UI attached (lazy.nvim's VeryLazy waits for UIEnter, and
-- LazyVim makes its mappings then), let the scheduled work run, then dump and quit.
function M.post()
  local function go()
    pcall(vim.api.nvim_exec_autocmds, "UIEnter", { modeline = false })
    vim.defer_fn(function()
      if package.loaded["lazy"] and not vim.g.did_very_lazy then
        note("VeryLazy fired by the import")
        pcall(vim.api.nvim_exec_autocmds, "User", { pattern = "VeryLazy", modeline = false })
      end
      vim.defer_fn(finish, 50)
    end, 150)
  end
  if vim.v.vim_did_enter == 1 then
    go()
  else
    vim.api.nvim_create_autocmd("VimEnter", {
      once = true,
      callback = function()
        vim.schedule(go)
      end,
    })
  end
end

return M
