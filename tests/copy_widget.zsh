# Fixture only. Called by a ZLE widget with a complete line from a private
# pipe or Unix socket. The test owns prompt_id. Never evaluate received bytes or use them
# as a function name, shell code, or an arithmetic expression.
glance_dispatch() {
  local expected
  (( prompt_id > 0 && prompt_id < 9223372036854775807 )) || return 1
  printf -v expected '%020d' "$prompt_id" || return 1
  [[ $1 == "$expected"/[1-5] ]] || return 1
  # Consume a matching token even if editing has started or coN is missing.
  (( ++prompt_id ))
  [[ $CONTEXT == start && -z $BUFFER && $KEYMAP == main &&
     $PENDING == 0 && $KEYS_QUEUED_COUNT == 0 && $REGION_ACTIVE == 0 ]] || return 1
  case $1 in
    */1) (( $+functions[co1] )) && co1 ;;
    */2) (( $+functions[co2] )) && co2 ;;
    */3) (( $+functions[co3] )) && co3 ;;
    */4) (( $+functions[co4] )) && co4 ;;
    */5) (( $+functions[co5] )) && co5 ;;
  esac
}
