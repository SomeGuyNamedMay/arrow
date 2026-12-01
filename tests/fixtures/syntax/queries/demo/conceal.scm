; For the conceal plugin's tests: `let` drawn as λ, and an identifier
; spelled `arrow` as →.
("let" @let (#set! conceal "λ") (#set! pad "false"))
((identifier) @arrow (#eq? @arrow "arrow") (#set! conceal "→"))
