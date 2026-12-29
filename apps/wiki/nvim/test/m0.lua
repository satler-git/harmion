vim.opt.runtimepath:prepend(vim.fn.getcwd() .. "/apps/wiki/nvim")
vim.cmd("runtime! plugin/wiki.lua")
vim.g.wiki_socket = vim.fn.getcwd() .. "/target/wiki-m0.sock"
vim.g.wiki_server_cmd = { vim.fn.getcwd() .. "/target/debug/wiki-server" }
vim.g.wiki_lsp_cmd = { vim.fn.getcwd() .. "/target/debug/wiki-lsp" }

local function server(args, stdin)
  local cmd = vim.list_extend({}, vim.g.wiki_server_cmd)
  vim.list_extend(cmd, args)
  vim.list_extend(cmd, { "--socket", vim.g.wiki_socket })
  local out = vim.fn.system(cmd, stdin or "")
  assert(vim.v.shell_error == 0, out)
  return vim.json.decode(out)
end

local snippet = server(
  { "create_snippet", "買い物ジャーナル", "--format", "hledger" },
  "2026-11-16 * 買い物\n    支出:食費   1,200 JPY\n"
)
local page = server(
  { "create_page", "家計の記録" },
  "# 家計の記録\n\n毎月の支出を hledger のジャーナルで管理している。\n"
)
vim.cmd("WikiOpen " .. page.id)
local lines = vim.api.nvim_buf_get_lines(0, 0, -1, false)
assert(vim.b.wiki_id == page.id, "expected " .. page.id .. ", got " .. tostring(vim.b.wiki_id))
assert(vim.bo.filetype == "markdown", "expected markdown, got " .. vim.bo.filetype)
assert(table.concat(lines, "\n"):find("家計の記録", 1, true), "page body missing")
print("opened " .. page.id .. ", buf=" .. vim.api.nvim_buf_get_name(0) .. ", rev=" .. vim.b.wiki_rev)

vim.api.nvim_buf_set_lines(0, 0, 1, false, { "# 家計の記録 (edited)" })
vim.cmd("write")
assert(vim.b.wiki_rev == 2, "expected rev 2, got " .. tostring(vim.b.wiki_rev))
print("saved " .. page.id .. ", rev=" .. vim.b.wiki_rev)

local first = vim.api.nvim_get_current_buf()
vim.cmd("WikiOpen " .. page.id)
assert(vim.api.nvim_get_current_buf() == first, "reopen should reuse the existing buffer")

vim.cmd("WikiOpen " .. snippet.id)
assert(vim.bo.filetype == "ledger", "expected ledger, got " .. vim.bo.filetype)
assert(vim.api.nvim_buf_get_name(0) == "wiki://" .. snippet.id, "unexpected buffer name")
print("opened snippet, ft=" .. vim.bo.filetype .. ", rev=" .. vim.b.wiki_rev)

vim.cmd("qa!")
