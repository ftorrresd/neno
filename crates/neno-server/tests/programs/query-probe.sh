# A program that asks the terminal questions, as vim, neovim or a coding
# agent does when it starts, and records every answer.
#
#   bash query-probe.sh OUT [GO]
#
# Waits until the file GO exists (if given), sends each query, waits for its
# answer, and writes one line per query to OUT: its name, a tab, and the
# bytes that came back (empty if none came in time). Last comes `leftover`:
# anything that arrived after the last answer, such as a second reply.
out=$1
go=$2
if [ -n "$go" ]; then
  while [ ! -e "$go" ]; do sleep 0.05; done
fi
saved=$(stty -g)
stty raw -echo
exec 3>"$out.part"

# ask NAME QUERY LAST-BYTE-OF-THE-REPLY [SECONDS]
ask() {
  reply=
  printf '%b' "$2"
  if IFS= read -r -s -d "$3" -t "${4:-5}" reply; then
    reply=$reply$3
  fi
  printf '%s\t%s\n' "$1" "$reply" >&3
}

bel=$(printf '\a')
ask da1 '\e[c' c
ask da2 '\e[>c' c
ask status '\e[5n' n
ask cursor-position '\e[5;7H\e[6n' R
ask light-or-dark '\e[?996n' n
ask foreground '\e]10;?\a' "$bel"
ask background '\e]11;?\a' "$bel"
ask cursor-colour '\e]12;?\a' "$bel"
ask colour-1 '\e]4;1;?\a' "$bel"
ask colour-200 '\e]4;200;?\a' "$bel"
ask cell-size '\e[16t' t
ask text-area-pixels '\e[14t' t
ask text-area-cells '\e[18t' t
ask kitty-keyboard '\e[?u' u
ask wraparound-mode '\e[?7$p' y
ask version '\e[>q' '\'
ask clipboard-read '\e]52;c;?\a' "$bel" 1

leftover=
IFS= read -r -s -N 4096 -t 0.5 leftover
printf 'leftover\t%s\n' "$leftover" >&3

stty "$saved"
exec 3>&-
mv "$out.part" "$out"
