; Text objects for ast mode's tests, named as nvim-treesitter and Helix name
; them. The demo language has no functions, so blocks stand in for them.
(block) @function.around
(binding) @parameter.around
(binding name: (identifier) @parameter.inside)
(comment) @comment.around
