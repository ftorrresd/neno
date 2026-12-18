# A program that watches the terminal's colours, as vim, neovim or delta
# does, and shows every byte it receives on the screen.
#
#   bash theme-probe.sh
#
# Takes one-key commands from its input:
#
#   a  ask: "ask N", then the colour and light/dark queries, then a DA1
#      query whose reply ends the round with "done N"
#   r  turn on colour-scheme reports (mode 2031): "reports on"
#   c  set colours itself (OSC 10, 11, 12, 4 and Kitty's OSC 21): "set"
#   x  exit
#
# Each escape sequence it receives is shown on a line of its own, with ESC
# as ^[ and BEL as ^G: "reply ..." inside an ask round, "report ..."
# outside one (an unsolicited colour-scheme report).
export LC_ALL=C
saved=$(stty -g)
stty raw -echo
esc=$(printf '\033')
bel=$(printf '\007')
rounds=0
asking=
sequence=
show() {
  local text=${1//$esc/^[}
  printf '%s\r\n' "${text//$bel/^G}"
}
ended() {
  # The whole of $sequence was received.
  if [ -n "$asking" ] && [ "$sequence" = "$esc[?62;22c" ]; then
    printf 'done %s\r\n' "$rounds"
    asking=
  elif [ -n "$asking" ]; then
    show "reply $sequence"
  else
    show "report $sequence"
  fi
  sequence=
}
printf 'probe ready\r\n'
while IFS= read -r -s -N 1 byte; do
  if [ -n "$sequence" ]; then
    sequence=$sequence$byte
    case $sequence in
      "$esc]"*"$bel" | "$esc]"*"$esc\\") ended ;;
      "$esc]"*) ;;
      "$esc["?*) case $byte in [@-~]) ended ;; esac ;;
    esac
    continue
  fi
  case $byte in
    "$esc") sequence=$byte ;;
    a)
      rounds=$((rounds + 1))
      asking=1
      printf 'ask %s\r\n' "$rounds"
      printf '\033]10;?\007\033]11;?\007\033]12;?\007'
      printf '\033]4;1;?\007\033]4;200;?\007\033[?996n\033[c'
      ;;
    r) printf '\033[?2031h'; printf 'reports on\r\n' ;;
    c)
      printf '\033]10;#102030\007\033]11;#405060\007\033]12;#708090\007'
      printf '\033]4;1;#a0b0c0\007\033]21;200=#d0e0f0\033\\'
      printf 'set\r\n'
      ;;
    x) break ;;
  esac
done
printf '\033[?2031l'
stty "$saved"
