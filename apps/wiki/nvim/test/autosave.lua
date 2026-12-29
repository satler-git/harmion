vim.opt.runtimepath:prepend(vim.fn.getcwd() .. "/apps/wiki/nvim")
vim.g.wiki_socket = vim.fn.getcwd() .. "/target/wiki-auto.sock"
vim.g.wiki_server_cmd = { vim.fn.getcwd() .. "/target/debug/wiki-server" }
vim.g.wiki_lsp = false
vim.cmd("runtime! plugin/wiki.lua")

local function server(args, stdin)
  local cmd = vim.list_extend({}, vim.g.wiki_server_cmd)
  vim.list_extend(cmd, args)
  vim.list_extend(cmd, { "--socket", vim.g.wiki_socket })
  local out = vim.fn.system(cmd, stdin or "")
  assert(vim.v.shell_error == 0, out)
  return vim.json.decode(out)
end

local page = server({ "create_page", "Autosave" }, "# Original\n\nbody\n")
vim.cmd("WikiOpen " .. page.id)
local buf = vim.api.nvim_get_current_buf()
local rev = vim.b[buf].wiki_rev
vim.api.nvim_buf_set_lines(buf, 0, 1, false, { "# 自動保存" })
vim.cmd("doautocmd TextChanged")
local saved = vim.wait(4000, function()
  return vim.b[buf].wiki_rev > rev
end, 50)
assert(saved, "autosave did not advance the revision")
assert(vim.bo[buf].modified == false, "buffer still modified after autosave")
print("autosave: rev " .. rev .. " -> " .. vim.b[buf].wiki_rev)
vim.cmd("qa!")
