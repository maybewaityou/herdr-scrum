# What Herdr 0.9.5 does with workspaces, tabs and worktrees, for the tests that need more than
# one of them. They create the directory $state/workspaces, with `track_workspaces`.
#
# It has a directory for each open workspace, named after its number:
#   label      what it is called
#   checkout   only for that of a worktree, and for those that worktrees are grouped with: the
#              directory, the Git directory of the repository, and whether it is a linked worktree
#   began      the checkout that it was opened in, if any, until Herdr restarts
#   tabs/N     the label, the directory, the checkout and the Git directory of a tab
#   next_tab, next_pane
# $state/panes and the like say which panes there are, $state/busy has the ids of those that run
# something, and $state/text/ID is what a pane shows. What is closed goes to $state/gone.
open="$state/workspaces"

fail() { # CODE MESSAGE
  printf '{"error":{"code":"%s","message":"%s"}}\n' "$1" "$2" >&2
  exit 1
}
# Herdr answers one after the other. Without that, two could close the same tab, or get the same
# id for a new one. The lock goes with this process, however that ends.
wait_for_turn() {
  exec 9> "$state/turn"
  perl -e 'open(my $turn, ">&=", 9) or die $!; flock($turn, 2) or die $!' || fail no_turn "cannot lock $state/turn"
}
end_turn() { exec 9>&-; }
done_with() { # KIND WHAT
  printf '{"id":"cli:%s:%s","result":{"type":"ok"}}\n' "$1" "$2"
  exit 0
}
numbers_in() { # DIRECTORY; sets numbers, in their order and with a space after each
  ones="" tens="" hundreds="" thousands=""
  for file in "$1"/*; do
    file=${file##*/}
    case "$file" in
      [0-9]) ones="$ones$file " ;;
      [0-9][0-9]) tens="$tens$file " ;;
      [0-9][0-9][0-9]) hundreds="$hundreds$file " ;;
      [0-9][0-9][0-9][0-9]) thousands="$thousands$file " ;;
      [0-9]*)
        case "$file" in
          *[!0-9]*) ;;
          *) fail number_too_long "the fake herdr knows numbers of at most four digits, not $file" ;;
        esac
        ;;
    esac
  done
  numbers="$ones$tens$hundreds$thousands"
}
count_up() { # FILE; sets counted
  line_of "$1" 0
  counted=$((line + 1))
  echo "$counted" > "$1"
}
# Keep `next_pane` of WORKSPACE past the number of PANE, which is in it now.
keep_next_pane() { # WORKSPACE PANE
  line_of "$open/${1#w}/next_pane" 0
  pane_number="${2##*:p}"
  if [ "$pane_number" -gt "$line" ]; then echo "$pane_number" > "$open/${1#w}/next_pane"; fi
}
# Sets tabs_with_panes to the tab of each pane, for all the calls of `count_panes` after it.
look_at_panes() {
  tabs_with_panes=""
  for file in "$state"/panes/*; do
    [ -f "$file" ] || continue
    tab_of "${file##*/}"
    tabs_with_panes="$tabs_with_panes$its_tab "
  done
}
count_panes() { # TABS, as a pattern; sets counted
  counted=0
  for one in $tabs_with_panes; do
    case "$one" in $1) counted=$((counted + 1)) ;; esac
  done
}

# Sets checkout, git_dir, is_linked and is_grouped. A workspace that Herdr does not group belongs
# to wherever its first tab is.
belongs_to() { # NUMBER
  checkout=""
  git_dir=""
  is_linked=false
  is_grouped=false
  if [ -f "$open/$1/checkout" ]; then
    is_grouped=true
    { read -r checkout; read -r git_dir; read -r is_linked; } < "$open/$1/checkout"
    return
  fi
  numbers_in "$open/$1/tabs"
  { read -r _; read -r _; read -r checkout; read -r git_dir; } < "$open/$1/tabs/${numbers%% *}"
  [ "$checkout" = "${git_dir%/.git}" ] || is_linked=true
}
# Whether the checkout that a workspace was opened in is gone. Herdr still looks for it there.
is_lost() { # NUMBER; sets began
  line_of "$open/$1/began"
  began="$line"
  [ ! -f "$open/$1/checkout" ] && [ -n "$began" ] && [ ! -d "$began" ]
}
# The first workspace that belongs to a directory, or was opened there.
open_in() { # DIRECTORY; sets found, to nothing if there is none
  numbers_in "$open"
  for found in $numbers; do
    belongs_to "$found"
    [ "$checkout" = "$1" ] && return
    [ $is_grouped = true ] && continue
    line_of "$open/$found/began"
    [ "$line" = "$1" ] && return
  done
  found=""
}
# The workspace that Herdr groups the worktrees of a repository with.
parent_of() { # DIRECTORY; sets found like `open_in`
  numbers_in "$open"
  for found in $numbers; do
    belongs_to "$found"
    [ "$checkout" = "$1" ] && ! is_lost "$found" && return
  done
  open_in "$1"
}
# Whether worktrees are open that are grouped with a workspace.
has_group() { # NUMBER
  belongs_to "$1"
  if [ $is_grouped = false ] || [ "$is_linked" = true ]; then return 1; fi
  own="$git_dir"
  numbers_in "$open"
  for number in $numbers; do
    belongs_to "$number"
    if [ $is_grouped = true ] && [ "$is_linked" = true ] && [ "$git_dir" = "$own" ]; then return 0; fi
  done
  return 1
}
need_workspace() { # ID
  [ -d "$open/${1#w}" ] || fail workspace_not_found "workspace $1 not found"
}
need_tab() { # ID
  id=${1%%:*}
  [ -f "$open/${id#w}/tabs/${1##*:t}" ] || fail tab_not_found "tab $1 not found"
}

add_tab() { # NUMBER DIRECTORY LABEL; sets added to its number
  count_up "$open/$1/next_tab"
  added=$counted
  where=$(git -C "$2" rev-parse --path-format=absolute --show-toplevel --git-common-dir 2>/dev/null)
  printf '%s\n%s\n%s\n\n' "${3:-$added}" "$2" "$where" > "$open/$1/tabs/$added"
  count_up "$open/$1/next_pane"
  put_pane "w$1:p$counted" "w$1:t$added"
}
# Herdr gives the id of the newest workspace to another one once it is closed.
add_workspace() { # DIRECTORY LABEL; sets new to its number
  numbers_in "$open"
  new="${numbers% }"
  new=$((${new##* } + 1))
  mkdir -p "$open/$new/tabs"
  echo "$2" > "$open/$new/label"
  add_tab "$new" "$1" ""
  belongs_to "$new"
  echo "$checkout" > "$open/$new/began"
  [ -s "$state/focused_workspace" ] || echo "$new" > "$state/focused_workspace"
}
# Whoever has called Herdr dies with the pane that they run in.
drop_tab() { # ID
  id=${1%%:*}
  panes_in "$1"
  from=" $panes"
  for pane in $from; do drop_pane "$pane"; done
  rm -f "$open/${id#w}/tabs/${1##*:t}" "$state/tabs/$1/focused" "$state/tabs/$1/zoomed"
  case "$from" in *" ${HERDR_PANE_ID:-none} "*) kill -9 "$PPID" ;; esac
}
drop_workspace() { # NUMBER
  numbers_in "$open/$1/tabs"
  for tab in $numbers; do
    # Nothing dies before all of it is closed.
    HERDR_PANE_ID='' drop_tab "w$1:t$tab"
  done
  mkdir -p "$state/gone"
  count_up "$state/gone_count"
  mv "$open/$1" "$state/gone/$counted"
  line_of "$state/focused_workspace"
  if [ "$line" = "$1" ]; then
    numbers_in "$open"
    put_line "$state/focused_workspace" "${numbers%% *}"
  fi
  case "${HERDR_PANE_ID:-none}" in "w$1:"*) kill -9 "$PPID" ;; esac
}
close_tab() { # ID WHAT
  id=${1%%:*}
  numbers_in "$open/${id#w}/tabs"
  if [ "$numbers" = "${1##*:t} " ]; then
    has_group "${id#w}" && fail confirmation_required "closing this $2 would close a worktree group"
    drop_workspace "${id#w}"
  else
    drop_tab "$1"
  fi
}
# A pane that has moved may have opened a tab or workspace, or left one empty.
settle_move() { # FROM TO
  id=${2%%:*}
  into="$open/${id#w}/tabs"
  if [ ! -f "$into/${2##*:t}" ]; then
    mkdir -p "$into"
    printf 'Scrum\n\n\n\n' > "$into/${2##*:t}"
    [ -f "$open/${id#w}/label" ] || echo Scrum > "$open/${id#w}/label"
  fi
  panes_in "$1"
  [ -n "$panes" ] || close_tab "$1" pane
}

workspace_json() { # NUMBER, after `look_at_panes`
  line_of "$state/focused_workspace"
  if [ "$line" = "$1" ]; then focused=true; else focused=false; fi
  count_panes "w$1:*"
  numbers_in "$open/$1/tabs"
  tabs=0
  for one in $numbers; do tabs=$((tabs + 1)); done
  line_of "$open/$1/label"
  printf '{"workspace_id":"w%s","label":"%s","number":%s,"focused":%s,"active_tab_id":"w%s:t%s","tab_count":%s,"pane_count":%s,"agent_status":"unknown"' \
    "$1" "$line" "$1" "$focused" "$1" "${numbers%% *}" "$tabs" "$counted"
  belongs_to "$1"
  if [ $is_grouped = true ]; then
    printf ',"worktree":{"checkout_path":"%s","is_linked_worktree":%s,"repo_key":"%s","repo_name":"repo","repo_root":"%s"}' "$checkout" "$is_linked" "$git_dir" "${git_dir%/.git}"
  fi
  printf '}'
}
tab_json() { # ID, after `look_at_panes`
  id=${1%%:*}
  count_panes "$1"
  read -r line < "$open/${id#w}/tabs/${1##*:t}"
  printf '{"tab_id":"%s","workspace_id":"%s","label":"%s","number":%s,"pane_count":%s}' \
    "$1" "$id" "$line" "${1##*:t}" "$counted"
}
opened_json() { # TAB, after `look_at_panes`; it and its first pane
  printf '"tab":'
  tab_json "$1"
  panes_in "$1"
  printf ',"root_pane":'
  pane_json "${panes%% *}"
}

# Sets repository, its first directory, and parent, the workspace that its worktrees are grouped
# with, if there is one.
look_up_repository() { # ARGUMENTS
  flag_value --workspace "$@"
  workspace="$value"
  flag_value --cwd "$@"
  directory="$value"
  parent=""
  if [ -n "$workspace" ]; then
    [ -z "$directory" ] || fail invalid_request "--cwd and --workspace cannot be used together"
    need_workspace "$workspace"
    if is_lost "${workspace#w}"; then
      fail worktree_list_failed "fatal: cannot change to '$began': No such file or directory"
    fi
    belongs_to "${workspace#w}"
    directory="$checkout"
    [ -n "$directory" ] || fail not_git_worktree "Herdr worktree actions require a workspace inside a Git work tree"
    [ "$is_linked" = true ] || parent=${workspace#w}
  fi
  repository=$(git -C "$directory" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)
  [ -n "$repository" ] || fail not_git_worktree "Herdr worktree actions require a path inside a Git work tree"
  repository=${repository%/.git}
  if [ -z "$parent" ]; then
    parent_of "$repository"
    parent="$found"
  fi
}
worktree_json() { # PATH BRANCH PRUNABLE
  is_worktree=true
  [ "$1" = "$repository" ] && is_worktree=false
  open_in "$1"
  if [ -n "$found" ]; then workspace="\"w$found\""; else workspace=null; fi
  if [ -n "$2" ]; then branch="\"$2\"" detached=false; else branch=null detached=true; fi
  printf '{"path":"%s","branch":%s,"label":"repo","open_workspace_id":%s,"is_linked_worktree":%s,"is_bare":false,"is_detached":%s,"is_prunable":%s}' \
    "$1" "$branch" "$workspace" "$is_worktree" "$detached" "$3"
}
worktrees_json() { # LIST, as Git prints it
  path=""
  comma=""
  while read -r what value; do
    case "$what" in
      worktree) path="$value" on="" prunable=false ;;
      branch) on=${value#refs/heads/} ;;
      prunable) prunable=true ;;
      "")
        [ -n "$path" ] || continue
        printf '%s' "$comma"
        worktree_json "$path" "$on" "$prunable"
        path=""
        comma=,
        ;;
    esac
  done <<LIST
$1

LIST
}
group_with() { # NUMBER DIRECTORY IS-LINKED
  printf '%s\n%s\n%s\n' "$2" "$repository/.git" "$3" > "$open/$1/checkout"
}
# Answer with the workspace of a worktree, which Herdr opens if there is none.
open_worktree() { # PATH BRANCH ARGUMENTS
  path="$1"
  on="$2"
  shift 2
  flag_value --label "$@"
  label="$value"
  if [ -z "$parent" ] || is_lost "$parent"; then
    add_workspace "$repository" "${repository##*/}"
    parent=$new
  fi
  open_in "$path"
  into="$found"
  was_open=true
  if [ -z "$into" ]; then
    was_open=false
    add_workspace "$path" "$label"
    into=$new
    group_with "$parent" "$repository" false
  fi
  group_with "$into" "$path" true
  [ -z "$label" ] || echo "$label" > "$open/$into/label"
  case " $* " in *" --focus "*) echo "$into" > "$state/focused_workspace" ;; esac
  look_at_panes
  printf '{"id":"cli:worktree","result":{"type":"worktree_opened","already_open":%s,"workspace":' $was_open
  workspace_json "$into"
  printf ','
  numbers_in "$open/$into/tabs"
  opened_json "w$into:t${numbers%% *}"
  printf ',"worktree":'
  worktree_json "$path" "$on" false
  printf '}}\n'
  exit 0
}

# What an agent does may take long, and has nothing to do with all this.
[ "$1" = agent ] || wait_for_turn
case "$1 $2" in
  "workspace list")
    look_at_panes
    printf '{"id":"cli:workspace:list","result":{"type":"workspace_list","workspaces":['
    comma=""
    numbers_in "$open"
    for number in $numbers; do
      printf '%s' "$comma"
      workspace_json "$number"
      comma=,
    done
    printf ']}}\n'
    exit 0
    ;;
  "workspace create")
    flag_value --cwd "$@"
    directory="$value"
    flag_value --label "$@"
    add_workspace "$directory" "$value"
    look_at_panes
    printf '{"id":"cli:workspace:create","result":{"workspace":'
    workspace_json "$new"
    printf ','
    opened_json "w$new:t1"
    printf '}}\n'
    exit 0
    ;;
  "workspace close")
    need_workspace "$3"
    has_group "${3#w}" && fail workspace_group_close_required "workspace has linked worktree workspaces; use --group (close_group=true in the API) to close the group"
    echo "$3" >> "$state/closed"
    drop_workspace "${3#w}"
    done_with workspace close
    ;;
  "workspace rename")
    need_workspace "$3"
    echo "$4" > "$open/${3#w}/label"
    done_with workspace rename
    ;;
  "workspace focus")
    need_workspace "$3"
    echo "${3#w}" > "$state/focused_workspace"
    done_with workspace focus
    ;;
  "tab list")
    flag_value --workspace "$@"
    look_at_panes
    printf '{"id":"cli:tab:list","result":{"type":"tab_list","tabs":['
    comma=""
    numbers_in "$open"
    for number in $numbers; do
      [ "${value:-w$number}" = "w$number" ] || continue
      numbers_in "$open/$number/tabs"
      for tab in $numbers; do
        printf '%s' "$comma"
        tab_json "w$number:t$tab"
        comma=,
      done
    done
    printf ']}}\n'
    exit 0
    ;;
  "tab create")
    flag_value --workspace "$@"
    into="$value"
    need_workspace "$into"
    flag_value --cwd "$@"
    directory="$value"
    flag_value --label "$@"
    add_tab "${into#w}" "$directory" "$value"
    look_at_panes
    printf '{"id":"cli:tab:create","result":{'
    opened_json "$into:t$added"
    printf '}}\n'
    exit 0
    ;;
  "tab close")
    need_tab "$3"
    echo "$3" >> "$state/closed"
    close_tab "$3" tab
    done_with tab close
    ;;
  "tab rename")
    need_tab "$3"
    into=${3%%:*}
    into="$open/${into#w}/tabs/${3##*:t}"
    { echo "$4"; tail -n +2 "$into"; } > "$state/renamed" && mv "$state/renamed" "$into"
    done_with tab rename
    ;;
  "tab focus")
    need_tab "$3"
    into=${3%%:*}
    echo "${into#w}" > "$state/focused_workspace"
    echo "$3" > "$state/screen"
    cat "$state/tabs/$3/focused" > "$state/focus"
    done_with tab focus
    ;;
  "pane close")
    need_pane "$3"
    tab_of "$3"
    tab="$its_tab"
    panes_in "$tab"
    if [ "$panes" = "$3 " ]; then
      close_tab "$tab" pane
      done_with pane close
    fi
    ;;
  "pane run")
    need_pane "$3"
    mkdir -p "$state/text"
    [ -f "$state/text/$3" ] || printf '$ ' > "$state/text/$3"
    printf '%s\n$ ' "$4" >> "$state/text/$3"
    done_with pane run
    ;;
  "pane read")
    need_pane "$3"
    cat "$state/text/$3" 2>/dev/null || printf '$ '
    exit 0
    ;;
  "pane process-info")
    flag_value --pane "$@"
    pane="$value"
    need_pane "$pane"
    line_of "$state/shells/$pane" 100
    shell="$line"
    runs="$shell"
    has_line "$state/busy" "$pane" && runs=$((shell + 1))
    printf '{"id":"cli:pane:process_info","result":{"type":"pane_process_info","process_info":{"pane_id":"%s","shell_pid":%s,"foreground_processes":[{"pid":%s}]}}}\n' "$pane" "$shell" "$runs"
    exit 0
    ;;
  "worktree list")
    look_up_repository "$@"
    listed=$(git -C "$repository" worktree list --porcelain 2>&1) || fail worktree_list_failed "$listed"
    printf '{"id":"cli:worktree:list","result":{"type":"worktree_list","source":{"repo_key":"%s","repo_name":"repo","repo_root":"%s"%s},"worktrees":[' \
      "$repository/.git" "$repository" "${parent:+,\"source_workspace_id\":\"w$parent\"}"
    worktrees_json "$listed"
    printf ']}}\n'
    exit 0
    ;;
  "worktree create")
    look_up_repository "$@"
    end_turn
    # While one is being created, Git may fail to create or to read another one, and here it
    # always does.
    mkdir "$state/creating" 2>/dev/null || fail worktree_failed "fatal: failed to read .git/worktrees/other/commondir: Undefined error: 0"
    sleep 0.1
    flag_value --branch "$@"
    on="$value"
    flag_value --base "$@"
    base="$value"
    count_up "$state/wt_count"
    path="$state/wt/$counted"
    if git -C "$repository" show-ref --quiet --verify "refs/heads/$on"; then
      git -C "$repository" worktree add --quiet "$path" "$on" >&2 || exit 1
    else
      git -C "$repository" worktree add --quiet -b "$on" "$path" "${base:-HEAD}" >&2 || exit 1
    fi
    rmdir "$state/creating"
    wait_for_turn
    open_worktree "$(cd "$path" && pwd -P)" "$on" "$@"
    ;;
  "worktree open")
    look_up_repository "$@"
    flag_value --path "$@"
    path=$(cd "$value" 2>/dev/null && pwd -P)
    [ -n "$path" ] || fail worktree_not_found "worktree path not found"
    open_worktree "$path" "$(git -C "$path" symbolic-ref --quiet --short HEAD)" "$@"
    ;;
esac
