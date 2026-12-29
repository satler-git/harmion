vim.opt.runtimepath:prepend(vim.fn.getcwd() .. "/apps/wiki/nvim")
vim.g.wiki_socket = vim.fn.getcwd() .. "/target/wiki-m0.sock"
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

local page = server({ "create_page", "Bufread" }, "# Bufread\n")
vim.cmd("edit wiki://" .. page.id)
print("name=[" .. vim.api.nvim_buf_get_name(0) .. "] bt=" .. vim.bo.buftype)
print("id=" .. tostring(vim.b.wiki_id) .. " ft=" .. vim.bo.filetype)
assert(vim.api.nvim_buf_get_name(0) == "wiki://" .. page.id)
assert(vim.b.wiki_id == page.id)
assert(vim.bo.filetype == "markdown")
print("bufread: " .. vim.api.nvim_buf_get_name(0))
vim.cmd("qa!")
