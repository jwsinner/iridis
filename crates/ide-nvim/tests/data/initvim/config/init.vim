" A hand-written init.vim for Iridis's Neovim import tests (V-02).
" Plain Vim script, no plugin manager: what a long-time Vim user carries around.

let mapleader = ","
let maplocalleader = "\\"

set number relativenumber
set tabstop=4 shiftwidth=4 expandtab
set ignorecase smartcase
set scrolloff=8
set nowrap
set clipboard=unnamedplus
set timeoutlen=500
set cursorline

" Leave insert mode without reaching for Esc.
inoremap jk <Esc>
inoremap kj <Esc>

" Save and quit.
nnoremap <leader>w :w<CR>
nnoremap <leader>q :q<CR>
nnoremap <silent> <leader>h :nohlsearch<CR>

" Windows.
nnoremap <C-h> <C-w>h
nnoremap <C-j> <C-w>j
nnoremap <C-k> <C-w>k
nnoremap <C-l> <C-w>l
nnoremap <leader>v :vsplit<CR>

" Buffers.
nnoremap <Tab> :bnext<CR>
nnoremap <S-Tab> :bprevious<CR>
nnoremap <leader>x :bdelete<CR>

" Keep the selection when indenting.
vnoremap < <gv
vnoremap > >gv

" Yank to the end of the line, like D and C.
nnoremap Y y$

" Move lines up and down.
nnoremap <A-j> :m .+1<CR>==
nnoremap <A-k> :m .-2<CR>==

" Built-in LSP (Neovim 0.10+ has a client; these work without plugins).
nnoremap gd <cmd>lua vim.lsp.buf.definition()<CR>
nnoremap gr <cmd>lua vim.lsp.buf.references()<CR>
nnoremap K <cmd>lua vim.lsp.buf.hover()<CR>
nnoremap <leader>rn <cmd>lua vim.lsp.buf.rename()<CR>
nnoremap <leader>ca <cmd>lua vim.lsp.buf.code_action()<CR>
nnoremap <leader>f <cmd>lua vim.lsp.buf.format()<CR>
nnoremap [d <cmd>lua vim.diagnostic.goto_prev()<CR>
nnoremap ]d <cmd>lua vim.diagnostic.goto_next()<CR>
nnoremap <leader>e <cmd>lua vim.diagnostic.open_float()<CR>

" Plugin commands (fzf.vim, NERDTree, fugitive): the import maps them by name.
nnoremap <C-p> :Files<CR>
nnoremap <leader>g :Rg<CR>
nnoremap <leader>b :Buffers<CR>
nnoremap <leader>n :NERDTreeToggle<CR>
nnoremap <leader>gs :Git<CR>
nnoremap <leader>gb :Git blame<CR>

" Local leader, for Elixir files.
nnoremap <localleader>t :TestNearest<CR>
nnoremap <localleader>T :TestFile<CR>

" Vim script functions cannot come over.
nnoremap <leader>z :call ToggleZen()<CR>
nnoremap <expr> <leader>j v:count ? 'j' : 'gj'
