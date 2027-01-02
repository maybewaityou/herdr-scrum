//! Shared fixtures: temp boards, the fake `herdr` binary and CLI runners.

use std::env;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::BorrowedFd;
use std::os::unix::fs::{OpenOptionsExt, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command, ExitStatus, Output, Stdio};
use std::sync::{LazyLock, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use rustix::process::{Pid, ioctl_tiocsctty, setsid, test_kill_process};
use rustix::pty::{OpenptFlags, grantpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};
use serde_json::Value;

#[path = "../../src/signals.rs"]
mod signals;
#[path = "../../src/test_script.rs"]
mod test_script;
pub use test_script::{for_at_most, while_test_runs, write_script};

const FAKE_HERDR: &str = r#"#!/bin/sh
# The tests call this thousands of times, and each program or subshell that it starts costs more
# than reading a few files here. So functions leave what they find out in the variable that their
# comment names, instead of printing it for a `$(...)`, or they print a part of the answer. What
# looks at every workspace, tab or pane starts nothing at all.
log="${FAKE_HERDR_LOG:-/dev/null}"
state="${log}.state"
# The process of the test, so that a wait ends when the test is killed.
test_pid="${HERDR_SCRUM_TEST_PID:-$PPID}"
[ -d "$state" ] || mkdir -p "$state"
[ -n "${FAKE_BY_HAND:-}" ] || echo "$*" >> "$log"
# Once, whoever runs the command that $state/killed_at names is killed while it waits for this.
if [ -f "$state/killed_at" ] && IFS= read -r killed_at < "$state/killed_at" && [ "$killed_at" = "$1 $2" ]; then
  rm -f "$state/killed_at"
  kill -9 "$PPID"
  exit 1
fi

flag_value() { # FLAG ARGUMENTS; sets value
  wanted="$1"
  shift
  prev=""
  value=""
  for arg in "$@"; do
    if [ "$prev" = "$wanted" ]; then
      value="$arg"
    fi
    prev="$arg"
  done
}
# Sets line to the first line of a file, or to DEFAULT if there is no such file.
line_of() { # FILE DEFAULT
  line="${2:-}"
  [ -f "$1" ] && { line=""; IFS= read -r line; } 2>/dev/null < "$1"
}
has_line() { # FILE LINE
  while IFS= read -r line || [ -n "$line" ]; do
    [ "$line" = "$2" ] && return 0
  done 2>/dev/null < "$1"
  return 1
}
put_line() { # FILE LINE; without one, the file is empty
  if [ -n "$2" ]; then echo "$2" > "$1"; else : > "$1"; fi
}

# A session named in $state/silent_sessions does not answer `agent list`: it is busy.
# One named in $state/slow_sessions answers it a moment later.
if [ "$1 $2" = "agent list" ] && [ -n "${HERDR_SOCKET_PATH:-}" ]; then
  dir="${HERDR_SOCKET_PATH%/*}"
  herdr_session="${dir##*/}"
  if [ -f "$state/silent_sessions" ] && has_line "$state/silent_sessions" "$herdr_session"; then
    echo '{"error":{"code":"busy","message":"try again"}}' >&2
    exit 1
  fi
  if [ -f "$state/slow_sessions" ] && has_line "$state/slow_sessions" "$herdr_session"; then
    sleep 0.2
  fi
fi

# The panes that `add_pane` or the plugin opened. $state/panes holds a file with
# the tokens of each, perhaps after a comma, and $state/tabs a directory for each tab: "focused" names
# its pane with the focus, "zoomed" exists while that pane fills it. $state/focus
# is the pane with Herdr's own focus, $state/screen the tab that the user sees.
# $state/homes names the tab in which the plugin opened a pane.
tab_of() { # ID; sets its_tab
  line_of "$state/pane_tabs/$1" w1:t1
  its_tab="$line"
}
panes_in() { # TAB; sets panes, with a space after each
  panes=""
  for file in "$state"/panes/*; do
    [ -f "$file" ] || continue
    tab_of "${file##*/}"
    if [ "$its_tab" = "$1" ]; then panes="$panes${file##*/} "; fi
  done
}
need_pane() {
  if [ ! -f "$state/panes/$1" ]; then
    echo '{"error":{"code":"pane_not_found","message":"pane not found"}}' >&2
    exit 1
  fi
}
put_pane() { # ID TAB
  mkdir -p "$state/panes" "$state/pane_tabs" "$state/tabs/$2"
  [ -f "$state/panes/$1" ] || : > "$state/panes/$1"
  echo "$2" > "$state/pane_tabs/$1"
  echo "$1" > "$state/tabs/$2/focused"
}
drop_pane() { # ID
  tab_of "$1"
  left="$its_tab"
  rm -f "$state/panes/$1" "$state/pane_tabs/$1"
  # What belongs to its terminal ends with it, see `run_in_pane`.
  if [ -f "$state/shells/$1" ]; then
    line_of "$state/shells/$1"
    kill -9 "$line" 2>/dev/null
    rm -f "$state/shells/$1"
  fi
  line_of "$state/tabs/$left/focused"
  if [ "$line" = "$1" ]; then
    panes_in "$left"
    last="${panes% }"
    put_line "$state/tabs/$left/focused" "${last##* }"
    if [ -f "$state/tabs/$left/zoomed" ]; then rm -f "$state/tabs/$left/zoomed"; fi
  fi
}
new_pane_id() { # WORKSPACE; sets id
  line_of "$state/pane_count" 1
  number=$((line + 1))
  echo "$number" > "$state/pane_count"
  id="$1:p$number"
}
# Sets number to the largest number of a tab that WORKSPACE has, or 0.
last_tab() { # WORKSPACE
  number=0
  for file in "$state"/pane_tabs/*; do
    [ -f "$file" ] || continue
    line_of "$file"
    case "$line" in
      "$1":t*)
        tab_number=${line##*:t}
        case "$tab_number" in
          ''|*[!0-9]*) continue ;;
        esac
        [ "$tab_number" -gt "$number" ] && number="$tab_number"
        ;;
    esac
  done
}
pane_json() { # ID
  tab_of "$1"
  line_of "$state/focus"
  if [ "$1" = "$line" ]; then focused=true; else focused=false; fi
  line_of "$state/pane_status" unknown
  status="$line"
  in_tab="${its_tab%%:*}/tabs/${its_tab##*:t}"
  cwd=""
  { read -r _; IFS= read -r cwd; } 2>/dev/null < "$state/workspaces/${in_tab#w}"
  line_of "$state/panes/$1"
  printf '{"pane_id":"%s","tab_id":"%s","workspace_id":"%s","label":"Scrum","focused":%s,"agent_status":"%s","tokens":{%s}%s}' "$1" "$its_tab" "${its_tab%%:*}" "$focused" "$status" "${line#,}" "${cwd:+,\"cwd\":\"$cwd\"}"
}
layout_json() { # TAB
  panes_in "$1"
  ids=""
  for one in $panes; do ids="${ids:+$ids,}{\"pane_id\":\"$one\"}"; done
  if [ -z "$ids" ]; then printf null; return; fi
  if [ -f "$state/tabs/$1/zoomed" ]; then zoomed=true; else zoomed=false; fi
  line_of "$state/tabs/$1/focused"
  printf '{"tab_id":"%s","workspace_id":"%s","focused_pane_id":"%s","zoomed":%s,"panes":[%s]}' "$1" "${1%%:*}" "$line" "$zoomed" "$ids"
}

# Answer `KIND focus ID`. A closed workspace takes its tabs with it.
focus() {
  if has_line "$state/closed" "$3" || has_line "$state/closed" "${3%%:*}"; then
    printf '{"error":{"code":"%s_not_found","message":"%s %s not found"}}\n' "$1" "$1" "$3" >&2
    exit 1
  fi
  if [ "$1" = tab ]; then
    echo "$3" > "$state/screen"
    cat "$state/tabs/$3/focused" > "$state/focus" 2>/dev/null
  fi
  printf '{"id":"cli:%s:focus","result":{"type":"%s_info"}}\n' "$1" "$1"
}

if [ -d "$state/workspaces" ]; then
@WORKSPACES@
fi

case "$1" in
  --version)
    echo 'herdr 0.9.5'
    ;;
  workspace)
    case "$2" in
      list)
        printf '{"id":"cli:workspace:list","result":{"type":"workspace_list","workspaces":['
        comma=""
        for kind in workspace_id:workspace_label worktree_workspace:worktree_label; do
          [ -f "$state/${kind%:*}" ] || continue
          line_of "$state/${kind%:*}"
          id="$line"
          line_of "$state/${kind#*:}"
          printf '%s{"workspace_id":"%s","label":"%s","focused":false}' "$comma" "$id" "$line"
          comma=,
        done
        printf ']}}\n'
        ;;
      create)
        flag_value --label "$@"
        printf 'w9' > "$state/workspace_id"
        printf '%s' "$value" > "$state/workspace_label"
        echo '{"id":"cli:workspace:create","result":{"workspace":{"workspace_id":"w9","label":"demo"},"tab":{"tab_id":"w9:t1","workspace_id":"w9"},"root_pane":{"pane_id":"w9:p1","tab_id":"w9:t1"}}}'
        ;;
      close)
        line_of "$state/worktree_workspace"
        if [ "$3" = "$line" ]; then
          rm -f "$state/worktree_workspace"
        fi
        # Herdr kills whatever runs in a closed workspace, including a finalizer
        # that is waiting for this very command.
        if grep -q "^agent start finalize-.* --pane $3:" "$log"; then
          kill -9 "$PPID"
        fi
        echo "$3" >> "$state/closed"
        for pane in "$state"/panes/"$3":*; do rm -f "$pane"; done
        echo '{"id":"cli:workspace:close","result":{"type":"ok"}}'
        ;;
      focus)
        focus "$@"
        ;;
      report-metadata)
        echo '{"id":"cli:workspace:report-metadata","result":{"type":"ok"}}'
        ;;
      *)
        echo '{"error":{"code":"unexpected","message":"unexpected workspace command"}}' >&2
        exit 1
        ;;
    esac
    ;;
  tab)
    case "$2" in
      create)
        line_of "$state/tab_count" 0
        count=$((line + 1))
        printf '%s' "$count" > "$state/tab_count"
        flag_value --workspace "$@"
        ws="$value"
        number=$((count + 1))
        tab="$ws:t$number"
        pane="$ws:p$number"
        printf '{"id":"cli:tab:create","result":{"tab":{"tab_id":"%s","workspace_id":"%s"},"root_pane":{"pane_id":"%s","tab_id":"%s"}}}\n' "$tab" "$ws" "$pane" "$tab"
        ;;
      close)
        echo "$3" >> "$state/closed"
        panes_in "$3"
        for pane in $panes; do rm -f "$state/panes/$pane"; done
        echo '{"id":"cli:tab:close","result":{"type":"ok"}}'
        ;;
      focus)
        focus "$@"
        ;;
      *)
        echo '{"error":{"code":"unexpected","message":"unexpected tab command"}}' >&2
        exit 1
        ;;
    esac
    ;;
  pane)
    case "$2" in
      list)
        printf '{"id":"cli:pane:list","result":{"type":"pane_list","panes":['
        comma=""
        for pane in "$state"/panes/*; do
          [ -f "$pane" ] || continue
          printf '%s' "$comma"
          pane_json "${pane##*/}"
          comma=,
        done
        printf ']}}\n'
        ;;
      get)
        # A pane that has moved also answers to its old id.
        line_of "$state/moved/$3" "$3"
        id="$line"
        need_pane "$id"
        printf '{"id":"cli:pane:get","result":{"type":"pane_info","pane":'
        pane_json "$id"
        printf '}}\n'
        ;;
      process-info)
        flag_value --pane "$@"
        need_pane "$value"
        line_of "$state/shells/$value" 100
        printf '{"id":"cli:pane:process_info","result":{"type":"pane_process_info","process_info":{"pane_id":"%s","shell_pid":%s,"foreground_processes":[]}}}\n' "$value" "$line"
        ;;
      layout)
        need_pane "$4"
        tab_of "$4"
        printf '{"id":"cli:pane:layout","result":{"type":"pane_layout","layout":'
        layout_json "$its_tab"
        printf '}}\n'
        ;;
      zoom)
        # The focus goes along, but the user keeps seeing the same tab.
        need_pane "$3"
        tab_of "$3"
        tab="$its_tab"
        mkdir -p "$state/tabs/$tab"
        echo "$3" > "$state/focus"
        echo "$3" > "$state/tabs/$tab/focused"
        rm -f "$state/tabs/$tab/zoomed"
        panes_in "$tab"
        # With more than one pane, there is a space between them.
        case "$4 ${panes% }" in "--on "*" "*) : > "$state/tabs/$tab/zoomed" ;; esac
        echo '{"id":"cli:pane:zoom","result":{"type":"pane_zoom"}}'
        ;;
      move)
        need_pane "$3"
        tab_of "$3"
        from="$its_tab"
        flag_value --tab "$@"
        tab="$value"
        fresh=""
        case " $* " in
          *" --new-tab "*)
            fresh=tab
            flag_value --workspace "$@"
            ws="${value:-${from%%:*}}"
            ;;
          *" --new-workspace "*) fresh=workspace ;;
        esac
        # Herdr reports this as a success.
        if [ -f "$state/tabs/$from/zoomed" ] || [ -f "$state/moves_refused" ] ||
           { [ -z "$fresh" ] && [ -f "$state/tabs/$tab/zoomed" ]; }; then
          printf '{"id":"cli:pane:move","result":{"type":"pane_move","move_result":{"changed":false,"reason":"zoomed_tab","pane":'
          pane_json "$3"
          printf '}}}\n'
          exit 0
        fi
        if [ "$fresh" = tab ]; then
          if [ -d "$state/workspaces" ]; then
            mkdir -p "$open/${ws#w}/tabs"
            while :; do
              count_up "$open/${ws#w}/next_tab"
              [ -f "$open/${ws#w}/tabs/$counted" ] || break
            done
            tab="$ws:t$counted"
          else
            last_tab "$ws"
            line_of "$state/tab_count" 0
            [ "$((line + 1))" -gt "$number" ] && number=$((line + 1))
            number=$((number + 1))
            while :; do
              panes_in "$ws:t$number"
              [ -n "$panes" ] || break
              number=$((number + 1))
            done
            tab="$ws:t$number"
            # `tab create` numbers the next tab with tab_count + 2, and it has to be past this.
            [ "$line" -ge $((number - 1)) ] || echo $((number - 1)) > "$state/tab_count"
          fi
        elif [ "$fresh" = workspace ]; then
          if [ -d "$state/workspaces" ]; then
            numbers_in "$open"
            new=0
            for one in $numbers; do new=$one; done
            new=$((new + 1))
            tab="w$new:t1"
            mkdir -p "$open/$new/tabs"
            echo 1 > "$open/$new/next_tab"
            echo 0 > "$open/$new/next_pane"
          else
            # 8 and 9 are the workspaces of `worktree create` and `workspace create`.
            new=7
            while :; do
              case "$new" in 8|9) new=$((new + 1)); continue ;; esac
              used=""
              for file in "$state"/pane_tabs/*; do
                [ -f "$file" ] || continue
                line_of "$file"
                case "$line" in "w$new":*) used=1; break ;; esac
              done
              [ -n "$used" ] || break
              new=$((new + 1))
            done
            tab="w$new:t1"
          fi
        fi
        id="$3"
        line_of "$state/panes/$3"
        tokens="$line"
        drop_pane "$3"
        if [ "${tab%%:*}" != "${from%%:*}" ]; then
          new_pane_id "${tab%%:*}"
          mkdir -p "$state/moved"
          echo "$id" > "$state/moved/$3"
          mv "$state/homes/$3" "$state/homes/$id" 2>/dev/null
        fi
        put_pane "$id" "$tab"
        printf '%s' "$tokens" > "$state/panes/$id"
        case " $* " in *" --focus "*) echo "$id" > "$state/focus"; echo "$tab" > "$state/screen" ;; esac
        if [ -d "$state/workspaces" ]; then
          keep_next_pane "${tab%%:*}" "$id"
          # settle_move and what it calls change `id` and `from` as well.
          moved_pane="$id"
          moved_from="$from"
          settle_move "$from" "$tab"
          id="$moved_pane"
          from="$moved_from"
        fi
        printf '{"id":"cli:pane:move","result":{"type":"pane_move","move_result":{"changed":true,"pane":'
        pane_json "$id"
        printf ',"source_layout":'
        layout_json "$from"
        printf '}}}\n'
        ;;
      close)
        # The tab loses its zoom, whichever of its panes had it. Only where the
        # plugin opened the pane does Herdr bring the zoom back.
        need_pane "$3"
        tab_of "$3"
        tab="$its_tab"
        drop_pane "$3"
        line_of "$state/homes/$3"
        [ "$line" = "$tab" ] || rm -f "$state/tabs/$tab/zoomed"
        panes_in "$tab"
        [ -n "$panes" ] || rm -rf "$state/tabs/$tab"
        echo '{"id":"cli:pane:close","result":{"type":"ok"}}'
        ;;
      run)
        echo '{"id":"cli:pane:run","result":{"type":"ok"}}'
        ;;
      report-metadata)
        if [ -f "$state/panes/$3" ]; then
          flag_value --token "$@"
          # In one go: several processes may report for the same pane at the same time.
          printf ',"%s":"%s"' "${value%%=*}" "${value#*=}" >> "$state/panes/$3"
        fi
        echo '{"id":"cli:pane:report-metadata","result":{"type":"ok"}}'
        ;;
      *)
        echo '{"error":{"code":"unexpected","message":"unexpected pane command"}}' >&2
        exit 1
        ;;
    esac
    ;;
  plugin)
    case "$2 $3" in
      "pane open")
        # An overlay opens over the pane that the user is in.
        line_of "$state/screen" w1:t1
        tab="$line"
        new_pane_id "${tab%%:*}"
        put_pane "$id" "$tab"
        mkdir -p "$state/homes"
        echo "$tab" > "$state/homes/$id"
        : > "$state/tabs/$tab/zoomed"
        echo "$id" > "$state/focus"
        printf '{"id":"cli:plugin","result":{"type":"plugin_pane_opened","plugin_pane":{"entrypoint":"board","pane":'
        pane_json "$id"
        printf '}}}\n'
        ;;
      "pane focus")
        if [ ! -f "$state/panes/$4" ]; then
          echo '{"error":{"code":"plugin_pane_not_found","message":"plugin pane not found"}}' >&2
          exit 1
        fi
        tab_of "$4"
        echo "$4" > "$state/focus"
        echo "$4" > "$state/tabs/$its_tab/focused"
        echo '{"id":"cli:plugin","result":{"type":"plugin_pane_focused"}}'
        ;;
      *)
        echo '{"error":{"code":"unexpected","message":"unexpected plugin command"}}' >&2
        exit 1
        ;;
    esac
    ;;
  worktree)
    case "$2" in
      list)
        if [ -f "$state/worktree_path" ]; then
          line_of "$state/worktree_path"
          path="$line"
          line_of "$state/worktree_branch"
          branch="$line"
          detached=false
          if [ -d "$path" ] && git -C "$path" rev-parse --git-dir >/dev/null 2>&1; then
            if actual=$(git -C "$path" symbolic-ref --quiet --short HEAD 2>/dev/null); then
              branch="$actual"
            else
              branch=""
              detached=true
            fi
          fi
          if [ -z "$branch" ]; then branch_json=null; detached=true; else branch_json="\"$branch\""; fi
          line_of "$state/worktree_label"
          label="$line"
          line_of "$state/worktree_workspace"
          if [ -n "$line" ]; then open="\"$line\""; else open="null"; fi
          if [ -d "$path" ]; then prunable=false; else prunable=true; fi
          line_of "$state/earlier_worktrees"
          printf '{"id":"cli:worktree:list","result":{"type":"worktree_list","source":{"repo_root":"/tmp/repo","source_workspace_id":"w1"},"worktrees":[%s{"path":"%s","branch":%s,"label":"%s","open_workspace_id":%s,"is_linked_worktree":true,"is_bare":false,"is_detached":%s,"is_prunable":%s}]}}\n' "$line" "$path" "$branch_json" "$label" "$open" "$detached" "$prunable"
        else
          line_of "$state/earlier_worktrees"
          printf '{"id":"cli:worktree:list","result":{"type":"worktree_list","source":{"repo_root":"/tmp/repo","source_workspace_id":"w1"},"worktrees":[%s]}}\n' "${line%,}"
        fi
        ;;
      create|open)
        if [ "$2" = open ]; then
          flag_value --path "$@"
          if [ -z "$value" ] || [ ! -d "$value" ]; then
            echo '{"error":{"code":"worktree_not_found","message":"worktree path not found"}}' >&2
            exit 1
          fi
        fi
        flag_value --branch "$@"
        branch="$value"
        if [ -z "$branch" ]; then line_of "$state/worktree_branch"; branch="$line"; fi
        if [ "$branch" = "${FAKE_BROKEN_BRANCH:-none}" ]; then
          echo '{"error":{"code":"worktree_failed","message":"no space left"}}' >&2
          exit 1
        fi
        flag_value --path "$@"
        path="${value:-$state/wt-checkout}"
        if [ "$2" = create ] && [ -f "$state/worktree_create_path" ]; then
          line_of "$state/worktree_create_path"
          path="$line"
        fi
        flag_value --label "$@"
        label="$value"
        # Herdr checks out a branch that exists, and cuts a new one from --base, or from
        # HEAD without it. There is only one checkout here, so a second one stays a fiction.
        if [ "$2" = create ] && [ ! -e "$path" ]; then
          flag_value --cwd "$@"
          repo="$value"
          flag_value --base "$@"
          base="$value"
          if git -C "$repo" rev-parse --verify --quiet "refs/heads/$branch" >/dev/null 2>&1; then
            git -C "$repo" worktree add --quiet "$path" "$branch" 2>/dev/null
          else
            git -C "$repo" worktree add --quiet -b "$branch" "$path" "${base:-HEAD}" 2>/dev/null
          fi
        fi
        printf '%s' "$branch" > "$state/worktree_branch"
        printf '%s' "$path" > "$state/worktree_path"
        printf '%s' "$label" > "$state/worktree_label"
        printf 'w8' > "$state/worktree_workspace"
        rm -f "$state/closed"
        printf '{"id":"cli:worktree:create","result":{"type":"worktree_created","workspace":{"workspace_id":"w8","label":"demo"},"tab":{"tab_id":"w8:t1","workspace_id":"w8"},"root_pane":{"pane_id":"w8:p1","tab_id":"w8:t1"},"worktree":{"path":"%s","branch":"%s","label":"%s","is_linked_worktree":true,"is_bare":false,"is_detached":false,"is_prunable":false}}}\n' "$path" "$branch" "$label"
        ;;
      *)
        echo '{"error":{"code":"unexpected","message":"unexpected worktree command"}}' >&2
        exit 1
        ;;
    esac
    ;;
  agent)
    case "$2" in
      list)
        if [ -f "$state/list_slow" ]; then sleep 1; fi
        if [ -f "$state/agents.json" ]; then
          cat "$state/agents.json"
        elif [ -n "${FAKE_AGENT_STATUS:-}" ]; then
          printf '{"id":"cli:agent:list","result":{"type":"agent_list","agents":[{"agent":"claude","name":"reviewer","agent_status":"%s","pane_id":"w1:p1","workspace_id":"w1","tokens":{}}]}}\n' "$FAKE_AGENT_STATUS"
        else
          echo '{"id":"cli:agent:list","result":{"type":"agent_list","agents":[]}}'
        fi
        ;;
      start|prompt)
        if [ "$2" = start ] && [ -f "$state/agents_broken" ]; then
          echo '{"error":{"code":"agent_failed","message":"agent did not boot"}}' >&2
          exit 1
        fi
        # An agent that has a question before it can be briefed. Herdr notices that
        # while it starts, or a moment later ("late").
        if [ "$2" = start ] && [ -f "$state/agents_waiting" ]; then
          flag_value --pane "$@"
          [ -f "$state/panes/$value" ] || put_pane "$value" "${value%:p*}:t${value##*:p}"
          line_of "$state/agents_waiting"
          if [ "$line" != late ]; then
            echo "{\"error\":{\"code\":\"agent_not_ready\",\"message\":\"agent $3 is blocked during startup and is not ready for prompts\"}}" >&2
            exit 1
          fi
        fi
        while [ "$2" = prompt ] && [ -f "$state/prompt_slow" ] && kill -0 "$test_pid" 2>/dev/null; do sleep 0.05; done
        if [ "$2" = prompt ] && [ -f "$state/prompt_broken" ]; then
          echo '{"error":{"code":"agent_prompt_failed","message":"the pane is gone"}}' >&2
          exit 1
        fi
        if [ "$2" = prompt ] && [ -f "$state/prompt_blocked" ]; then
          echo '{"error":{"code":"agent_blocked","message":"agent is waiting for input"}}' >&2
          exit 1
        fi
        while [ "$2" = start ] && [ -f "$state/agents_slow" ] && kill -0 "$test_pid" 2>/dev/null; do sleep 0.05; done
        flag_value --pane "$@"
        printf '{"id":"cli:agent","result":{"agent":{"agent":"claude","name":"%s","pane_id":"%s","agent_status":"idle"}}}\n' "$3" "$value"
        ;;
      wait)
        # Herdr waits for as long as it is told to; that would only slow tests down.
        if [ ! -f "$state/agents_waiting" ]; then
          echo '{"error":{"code":"timeout","message":"timed out waiting for agent status"}}' >&2
          exit 1
        fi
        printf '{"id":"cli:agent:wait","result":{"agent":{"agent":"claude","name":"%s","agent_status":"blocked"}}}\n' "$3"
        ;;
      read)
        printf 'recent output for %s\n' "$3"
        ;;
      focus)
        # Only a running agent can have the focus.
        if ! grep -qF "\"$3\"" "$state/agents.json" 2>/dev/null; then
          echo "{\"error\":{\"code\":\"agent_not_found\",\"message\":\"agent target $3 not found\"}}" >&2
          exit 1
        fi
        echo '{"id":"cli:agent:focus","result":{"type":"agent_info"}}'
        ;;
      *)
        echo '{"error":{"code":"unexpected","message":"unexpected agent command"}}' >&2
        exit 1
        ;;
    esac
    ;;
  *)
    echo '{"error":{"code":"unexpected","message":"unexpected command"}}' >&2
    exit 1
    ;;
esac
"#;

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/herdr")
        .join(name)
}

pub fn fake_herdr(dir: &Path) -> (PathBuf, PathBuf) {
    let script = dir.join("herdr");
    let log = dir.join("herdr.log");
    let body = FAKE_HERDR.replace("@WORKSPACES@", include_str!("fake_workspaces.sh"));
    link_script(&script, &body);
    (script, log)
}

/// Have the fake herdr open, group and close workspaces like the real one.
pub fn track_workspaces(log: &Path) {
    let state = PathBuf::from(format!("{}.state", log.display()));
    fs::create_dir_all(state.join("workspaces")).expect("fake herdr state dir");
}

/// `shell` is the process that runs in a pane. The fake herdr says so, and ends it with the pane.
pub fn run_in_pane(log: &Path, pane: &str, shell: u32) {
    let shells = PathBuf::from(format!("{}.state/shells", log.display()));
    fs::create_dir_all(&shells).expect("fake herdr state dir");
    fs::write(shells.join(pane), shell.to_string()).expect("write its shell");
}

/// The same as [`by_hand`], for somebody who wants to do something else at the same time.
pub fn command_by_hand(herdr: &Path, log: &Path, args: &[&str]) -> Command {
    let mut command = with_git(herdr);
    command.args(args).env("FAKE_HERDR_LOG", log);
    command.env("FAKE_BY_HAND", "1");
    command
}

/// What the user does in the fake herdr. Its log does not have it. Returns the `result`.
pub fn by_hand(herdr: &Path, log: &Path, args: &[&str]) -> Value {
    let output = command_by_hand(herdr, log, args).output();
    let output = output.expect("run fake herdr");
    assert!(output.status.success(), "{args:?}: {output:?}");
    let answer: Value = serde_json::from_slice(&output.stdout).expect("json");
    answer["result"].clone()
}

/// The user opens a workspace of the fake herdr in `directory`. Returns its id.
pub fn open_workspace(herdr: &Path, log: &Path, directory: &Path, label: &str) -> String {
    let directory = directory.to_str().expect("UTF-8");
    let create = ["workspace", "create", "--cwd", directory, "--label", label];
    let created = by_hand(herdr, log, &create);
    let id = created["workspace"]["workspace_id"].as_str();
    id.expect("its id").to_string()
}

/// Like [`write_script`], for a script that is the same in many tests: `path` becomes a
/// link to the only copy. macOS examines every file before it runs it for the first time,
/// and a copy for each test would have each of them wait for that.
pub fn link_script(path: &Path, body: &str) {
    static WRITING: Mutex<()> = Mutex::new(());
    let name = path.file_name().expect("a name").to_str().expect("UTF-8");
    let shared = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    {
        // A test that failed here has left nothing half done.
        let _one_at_a_time = WRITING.lock().unwrap_or_else(|error| error.into_inner());
        if fs::read_to_string(&shared).ok().as_deref() != Some(body) {
            // Another run of the tests may be using the old one.
            let new = shared.with_extension(process::id().to_string());
            write_script(&new, body);
            fs::rename(&new, &shared).expect("replace the script");
        }
    }
    symlink(&shared, path).expect("link the script");
}

/// Make the fake herdr list exactly one live agent.
pub fn list_agent(log: &Path, name: &str, pane: &str, status: &str) {
    list_agents(log, &[(name, pane, status)]);
}

/// Make the fake herdr list these live agents: name, pane and status.
pub fn list_agents(log: &Path, agents: &[(&str, &str, &str)]) {
    let agents: Vec<Value> = agents
        .iter()
        .map(|(name, pane, status)| {
            serde_json::json!({
                "agent": "claude", "name": name, "pane_id": pane, "agent_status": status,
            })
        })
        .collect();
    list_agents_as(log, agents);
}

/// The same with all that Herdr says about each agent.
pub fn list_agents_as(log: &Path, agents: Vec<Value>) {
    let list = serde_json::json!({ "result": { "agents": agents }});
    let state = PathBuf::from(format!("{}.state", log.display()));
    fs::create_dir_all(&state).expect("fake herdr state dir");
    // At once, because something may be reading the old one.
    let new = state.join("agents.json.new");
    fs::write(&new, list.to_string()).expect("write agent list");
    fs::rename(&new, state.join("agents.json")).expect("replace the agent list");
}

/// Give the fake herdr a pane with these tokens, `"name":"value"` each.
pub fn add_pane(log: &Path, pane: &str, tab: &str, tokens: &str) {
    let state = PathBuf::from(format!("{}.state", log.display()));
    let tab_dir = state.join("tabs").join(tab);
    for dir in [&state.join("panes"), &state.join("pane_tabs"), &tab_dir] {
        fs::create_dir_all(dir).expect("fake herdr state dir");
    }
    fs::write(state.join("panes").join(pane), tokens).expect("write pane");
    fs::write(state.join("pane_tabs").join(pane), tab).expect("write its tab");
    fs::write(tab_dir.join("focused"), pane).expect("write its focus");
}

/// A program that a test starts, as a command that its arguments and environment are added to.
///
/// Every program in the integration tests starts through this. It gives the program the default
/// handlers of the signals that a test in the background has ignored, and it tells the program
/// and the fake Herdr the process of the test, so that what they started ends when the test is
/// killed.
pub fn start(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command.env("HERDR_SCRUM_TEST_PID", process::id().to_string());
    signals::restore_default_handlers(&mut command);
    command
}

/// Close a tab or workspace of the fake herdr, as the user would.
pub fn close_surface(herdr: &Path, log: &Path, kind: &str, id: &str) {
    let status = start(herdr)
        .args([kind, "close", id])
        .env("FAKE_HERDR_LOG", log)
        .stdout(Stdio::null())
        .status()
        .expect("run fake herdr");
    assert!(status.success(), "{kind} close {id}");
}

/// `path` with the directory of the real Git before all others. A test puts its stand-ins
/// before that.
///
/// On a Mac, `/usr/bin/git` only looks for the real Git and runs it. That doubles the
/// processor time of most calls, and one run of the tests has thousands of them.
pub fn path_with_git(path: &str) -> String {
    static DIR: LazyLock<Option<String>> = LazyLock::new(|| {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let mut xcrun = start("xcrun");
        let found = xcrun.args(["-f", "git"]).output().ok()?;
        let git = String::from_utf8(found.stdout).ok()?;
        let dir = git.trim_end().strip_suffix("/git")?;
        found.status.success().then(|| dir.to_string())
    });
    match &*DIR {
        Some(dir) => format!("{dir}:{path}"),
        None => path.to_string(),
    }
}

/// `program` with the real Git in its `PATH`, and with the same settings of Git everywhere.
/// All that may run Git is started with this.
///
/// A test that needs the settings of whoever runs it passes on their computer and fails on
/// the CI machine, where nobody has told Git their name.
pub fn with_git(program: impl AsRef<OsStr>) -> Command {
    let mut command = start(program);
    let own = env::var("PATH").unwrap_or_default();
    let path = path_with_git(&own);
    if path != own {
        command.env("PATH", path);
    }
    command.envs(["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"].map(|file| (file, "/dev/null")));
    command.envs(["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME"].map(|name| (name, "Test")));
    command.envs(["GIT_AUTHOR_EMAIL", "GIT_COMMITTER_EMAIL"].map(|name| (name, "t@example.com")));
    command
}

pub fn herdr_scrum() -> Command {
    let mut command = with_git(env!("CARGO_BIN_EXE_herdr-scrum"));
    shorten_fixed_times(&mut command);
    command
}

/// How short the tests make the fixed times of the program, in milliseconds.
///
/// A freshly started agent, Reviewer or Finalizer is taken for stopped after `SETTLE_GRACE_MS`.
/// It is short enough that a test that waits for the stop does not wait twenty seconds, and long
/// enough for what a test does right after starting one. A test that relies on a fresh link not
/// becoming a stop while it runs uses `LONG_SETTLE_GRACE_MS` instead.
///
/// The same grace is all that keeps an item In Progress that goes back to an agent that the fake
/// herdr does not list, for example after `item unblock`. If the agent is meant to be still
/// there, list it with [`list_agent`]; if it is meant to be gone, use the long grace.
pub const SETTLE_GRACE_MS: &str = "1500";
/// How long between two copies of a shared board, so that a copy follows a change at once.
pub const COPY_INTERVAL_MS: &str = "50";
/// The same as a [`Duration`], for a test that waits for the main machine to do its step.
pub const COPY_INTERVAL: Duration = Duration::from_millis(50);
/// The least time between two steps of the Live Connection, and how often it looks for a wake.
pub const LIVE_MS: &str = "5";
/// How long a step gives the Hub before it gives up on an answer. Shorter than five seconds, so
/// that a step on a Hub that does not answer is over sooner; still long enough for a busy machine
/// to answer what it asks for in one step.
pub const HUB_LIMIT_MS: &str = "2500";
/// How long an editor that ignores the hangup gets to save what it wrote.
pub const EDITOR_GRACE_MS: &str = "1000";
/// The settle grace of a test that relies on a fresh link not becoming a stop while it runs. It
/// is long enough for a busy computer to finish the test, while aging a change by a minute or an
/// hour still passes it.
pub const LONG_SETTLE_GRACE_MS: &str = "30000";
/// How often to look for a copy, so that a join or a command does not wait out a longer pause.
/// It is the pace of a release build: a test that runs a command again and again while the main
/// machine is busy does not use up the Hub's 600 calls of a minute for this computer.
pub const POLL_MS: &str = "250";
/// How many times faster the animations of the board are, so that a test that waits for a light
/// or a glide does not wait seconds.
pub const ANIMATION_DIVISOR: &str = "10";

/// Make the fixed times of the program shorter, so that tests that do not check them do not wait
/// them out. Only a debug build reads these settings; release builds ignore them.
pub fn shorten_fixed_times(command: &mut Command) {
    command
        .env("HERDR_SCRUM_TEST_SETTLE_GRACE_MS", SETTLE_GRACE_MS)
        .env("HERDR_SCRUM_TEST_COPY_INTERVAL_MS", COPY_INTERVAL_MS)
        .env("HERDR_SCRUM_TEST_LIVE_MS", LIVE_MS)
        .env("HERDR_SCRUM_TEST_HUB_LIMIT_MS", HUB_LIMIT_MS)
        .env("HERDR_SCRUM_TEST_EDITOR_GRACE_MS", EDITOR_GRACE_MS)
        .env("HERDR_SCRUM_TEST_POLL_MS", POLL_MS)
        .env("HERDR_SCRUM_TEST_ANIMATION_DIVISOR", ANIMATION_DIVISOR);
}

/// Have a test that relies on a fresh link not becoming a stop keep the settle grace long, so
/// that it proves that nothing happens within the grace without waiting for the product's twenty
/// seconds.
pub fn keep_settle_grace(command: &mut Command) {
    command.env("HERDR_SCRUM_TEST_SETTLE_GRACE_MS", LONG_SETTLE_GRACE_MS);
}

/// Worktree mode needs a real Git working tree, and a commit on `main` that a
/// new worktree can start from.
pub fn git_init(dir: &Path) {
    git_run(dir, &["init", "--quiet", "-b", "main"]);
    git_run(dir, &["commit", "--quiet", "--allow-empty", "-m", "base"]);
}

/// Stands in for `herdr` in commands that should not need it. The tests may run
/// inside Herdr, and must not depend on what the agents there are doing.
const NO_HERDR: &str = "/nonexistent/herdr";

pub fn scrum(state: &Path, config: &Path, cwd: &Path, args: &[&str]) -> Output {
    herdr_scrum()
        .args(args)
        .current_dir(cwd)
        .env("HERDR_PLUGIN_STATE_DIR", state)
        .env("HERDR_PLUGIN_CONFIG_DIR", config)
        .env("HERDR_BIN_PATH", NO_HERDR)
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .env_remove("HERDR_PANE_ID")
        .output()
        .expect("run herdr-scrum")
}

pub fn scrum_json(state: &Path, config: &Path, cwd: &Path, args: &[&str]) -> Value {
    let output = scrum(state, config, cwd, args);
    assert!(
        output.status.success(),
        "command failed: {output:?}\nstderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("valid json")
}

/// The command of [`scrum_with_fake`], for a test that changes something else about it.
pub fn command_with_fake(
    state: &Path,
    config: &Path,
    cwd: &Path,
    herdr: &Path,
    log: &Path,
    agent_status: Option<&str>,
    args: &[&str],
) -> Command {
    let mut command = herdr_scrum();
    command
        .args(args)
        .current_dir(cwd)
        .env("HERDR_PLUGIN_STATE_DIR", state)
        .env("HERDR_PLUGIN_CONFIG_DIR", config)
        .env("HERDR_BIN_PATH", herdr)
        .env("FAKE_HERDR_LOG", log)
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .env_remove("HERDR_PANE_ID");

    if let Some(status) = agent_status {
        command.env("FAKE_AGENT_STATUS", status);
    } else {
        command.env_remove("FAKE_AGENT_STATUS");
    }
    command
}

pub fn scrum_with_fake(
    state: &Path,
    config: &Path,
    cwd: &Path,
    herdr: &Path,
    log: &Path,
    agent_status: Option<&str>,
    args: &[&str],
) -> Output {
    command_with_fake(state, config, cwd, herdr, log, agent_status, args)
        .output()
        .expect("run herdr-scrum")
}

pub fn scrum_json_with_fake(
    state: &Path,
    config: &Path,
    cwd: &Path,
    herdr: &Path,
    log: &Path,
    agent_status: Option<&str>,
    args: &[&str],
) -> Value {
    let output = scrum_with_fake(state, config, cwd, herdr, log, agent_status, args);
    assert!(
        output.status.success(),
        "command failed: {output:?}\nstderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("valid json")
}

pub fn scrum_with_path(
    state: &Path,
    config: &Path,
    cwd: &Path,
    bin_dir: &Path,
    args: &[&str],
) -> Output {
    let path = format!(
        "{}:{}",
        bin_dir.display(),
        path_with_git(&env::var("PATH").unwrap_or_default())
    );
    herdr_scrum()
        .args(args)
        .current_dir(cwd)
        .env("HERDR_PLUGIN_STATE_DIR", state)
        .env("HERDR_PLUGIN_CONFIG_DIR", config)
        .env("PATH", path)
        .env("HERDR_BIN_PATH", NO_HERDR)
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .env_remove("HERDR_PANE_ID")
        .output()
        .expect("run herdr-scrum")
}

pub fn scrum_with_stdin(
    state: &Path,
    config: &Path,
    cwd: &Path,
    args: &[&str],
    input: &str,
) -> Output {
    let mut child = herdr_scrum()
        .args(args)
        .current_dir(cwd)
        .env("HERDR_PLUGIN_STATE_DIR", state)
        .env("HERDR_PLUGIN_CONFIG_DIR", config)
        .env("HERDR_BIN_PATH", NO_HERDR)
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .env_remove("HERDR_PANE_ID")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn herdr-scrum");

    {
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(input.as_bytes()).expect("write stdin");
    }

    child.wait_with_output().expect("wait for herdr-scrum")
}

/// The token is only sent to the reviewer agent, so tests recover it from the
/// fake herdr prompt log rather than from CLI output.
pub fn token_from_log(log: &Path, needle: &str) -> String {
    let text = fs::read_to_string(log).expect("read fake herdr log");
    // Badge metadata also uses `--token`, so anchor on the agent's command.
    let command = text
        .find(needle)
        .unwrap_or_else(|| panic!("{needle} in agent prompt"));
    let marker = "--token ";
    let start =
        command + text[command..].find(marker).expect("token in agent prompt") + marker.len();
    text[start..]
        .split_whitespace()
        .next()
        .expect("token value")
        .to_string()
}

pub fn review_token_from_log(log: &Path) -> String {
    token_from_log(log, "item review finish")
}

pub fn finalize_token_from_log(log: &Path) -> String {
    token_from_log(log, "item finalize finish")
}

pub fn item_in_review_with_fake(
    state: &Path,
    config: &Path,
    project: &Path,
    herdr: &Path,
    log: &Path,
) -> String {
    scrum_json(
        state,
        config,
        project,
        &["item", "new", "review me", "--json"],
    );
    scrum_json(
        state,
        config,
        project,
        &["item", "move", "S-1", "ready", "--json"],
    );
    scrum_json_with_fake(
        state,
        config,
        project,
        herdr,
        log,
        None,
        &["item", "start", "S-1", "--agent", "claude", "--json"],
    );
    scrum_json(
        state,
        config,
        project,
        &["item", "move", "S-1", "review", "--json"],
    );
    "S-1".to_string()
}

/// Take down that the board `slug` has created the `worktree` of an item, as its start does. Any
/// other one is taken for a checkout of the human.
pub fn record_worktree(database: &Path, slug: &str, key: &str, worktree: &Path) {
    let worktree = worktree.canonicalize().expect("its real path");
    let recorded = rusqlite::Connection::open(database)
        .expect("open database")
        .execute(
            "UPDATE item SET worktree_path = ?1
             WHERE key = ?2 AND board_id = (SELECT id FROM board WHERE slug = ?3)",
            [worktree.to_str().expect("UTF-8"), key, slug],
        )
        .expect("record it");
    assert_eq!(recorded, 1, "{key} of {slug}");
}

pub fn git_run(dir: &Path, args: &[&str]) {
    let status = with_git("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed in {}", dir.display());
}

pub fn write_config(config: &Path, body: &str) {
    fs::create_dir_all(config).expect("config dir");
    fs::write(config.join("config.toml"), body).expect("write config");
}

pub fn walk_to_review(state: &Path, config: &Path, project: &Path, key: &str) {
    for status in ["ready", "in-progress", "review"] {
        scrum_json(
            state,
            config,
            project,
            &["item", "move", key, status, "--json"],
        );
    }
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = with_git("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Whether the Git here can make a merge again. An older one finds no Extra Changes.
pub fn can_merge_again() -> bool {
    let help = with_git("git").args(["merge-tree", "-h"]).output();
    let help = help.expect("run git");
    String::from_utf8_lossy(&[help.stdout, help.stderr].concat()).contains("--write-tree")
}

/// The configuration of a planner that ignores its input and prints `reply`. Do not write one
/// by hand: if it is invalid, the plugin falls back to its defaults and runs the real `pi`.
pub fn fake_planner(dir: &Path, reply: &str) -> String {
    let script = dir.join("fake-planner");
    let reply_file = dir.join("fake-planner-reply.json");
    fs::write(&reply_file, reply).expect("reply");
    write_script(
        &script,
        format!("#!/bin/sh\ncat '{}'\n", reply_file.display()),
    );
    format!(
        "[sprint_planner]\ncommand = \"{}\"\nargs = []\n",
        script.display()
    )
}

/// How long a test waits for something that has to happen. On a busy machine it can take
/// many times as long as it usually does.
///
/// It only keeps a test that waits for something that never comes from hanging; what has to
/// happen is judged by the order of events or by what the program says, not by how long it took.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// Have `hub run` wait an hour for its own next step, so that what a test means to see has
/// to come from the Hub's events, not from the next minute, however busy the computer is.
/// Only a debug build reads this.
pub fn without_own_steps(command: &mut Command) {
    command.env("HERDR_SCRUM_TEST_MINUTE_MS", "3600000");
}

/// Run a command that has to end and return its output, failing instead of waiting forever if
/// it does not. `PATIENCE` only keeps a broken program from hanging the test; the test itself
/// judges by what the command prints and changes. The output has to be piped.
#[track_caller]
pub fn output_within(mut command: Command, what: &str) -> Output {
    command.stdin(Stdio::null());
    let mut child = command.spawn().expect("start the command");
    let begun = Instant::now();
    loop {
        if child.try_wait().expect("ask for its end").is_some() {
            return child.wait_with_output().expect("its output");
        }
        if begun.elapsed() >= PATIENCE {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{what} did not end within {PATIENCE:?}");
        }
        sleep(Duration::from_millis(5));
    }
}

/// The same, but it has to end within `limit`.
#[track_caller]
pub fn output_within_at_most(mut command: Command, limit: Duration, what: &str) -> Output {
    command.stdin(Stdio::null());
    let mut child = command.spawn().expect("start the command");
    let begun = Instant::now();
    loop {
        if child.try_wait().expect("ask for its end").is_some() {
            return child.wait_with_output().expect("its output");
        }
        if begun.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{what} did not end within {limit:?}");
        }
        sleep(Duration::from_millis(5));
    }
}

/// Ask again and again until `done` says yes.
///
/// The longer it takes, the longer is the pause: a fifth of the time so far. So what happens
/// soon is noticed soon, and a fast computer does not ask much more often than a slow one.
///
/// Many tests ask with `hub status`. That is two calls to the Hub, which only answers 600 calls
/// of a machine in a minute. Once they are used up, the `hub run` of that machine gets no answer
/// either, and what the test waits for never happens. With these pauses, a whole minute of
/// waiting takes less than 300 calls, and the rest is for `hub run`.
#[track_caller]
pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let begun = Instant::now();
    while !done() {
        let waited = begun.elapsed();
        assert!(waited < PATIENCE, "waited in vain: {what}");
        sleep((waited / 5).clamp(Duration::from_millis(10), Duration::from_millis(500)));
    }
}

/// End the Herdr session that `server` stands for. Its socket stays, but nobody answers.
///
/// On macOS, a program that another test starts while the socket is being made inherits it,
/// and keeps it open for as long as it runs. The session would still seem to be there.
#[track_caller]
pub fn end_session(server: UnixListener) {
    let address = server.local_addr().expect("the address of the session");
    let socket = address.as_pathname().expect("its socket").to_path_buf();
    drop(server);
    wait_until("the session ends", || UnixStream::connect(&socket).is_err());
}

/// Whether the process runs whose id a script has written to `pid_file`.
pub fn is_running(pid_file: &Path) -> bool {
    let pid = fs::read_to_string(pid_file).expect("a pid file");
    let pid = pid.lines().next().and_then(|pid| pid.parse().ok());
    test_kill_process(pid.and_then(Pid::from_raw).expect("a pid")).is_ok()
}

/// A terminal: the end of the user, who presses keys and reads the screen, and the
/// end of the program in it.
///
/// Programs that other tests start meanwhile must not inherit the end of the user, or the
/// terminal stays when it is closed here. `openpt` cannot see to that on macOS, but `File`
/// does with everything it opens.
pub fn open_terminal() -> (File, File) {
    let user = File::options()
        .read(true)
        .write(true)
        .custom_flags(OpenptFlags::NOCTTY.bits().cast_signed())
        .open("/dev/ptmx")
        .expect("open a pty");
    grantpt(&user).expect("grant the pty");
    unlockpt(&user).expect("unlock the pty");
    let name = ptsname(&user, Vec::new()).expect("its name");
    let program = File::options()
        .read(true)
        .write(true)
        .open(name.to_str().expect("utf-8"))
        .expect("open the terminal");
    let size = Winsize {
        ws_row: 40,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    tcsetwinsize(&program, size).expect("set its size");
    (user, program)
}

/// Have `command` be the first process in `terminal`. Without a terminal of its own it
/// would still find the one that the tests run in, and take the size of that.
pub fn in_terminal(mut command: Command, terminal: &File) -> Command {
    let handle = || Stdio::from(terminal.try_clone().expect("clone the terminal"));
    command.stdin(handle()).stdout(handle()).stderr(handle());
    // SAFETY: both functions may be called between fork and exec, and stdin is open.
    unsafe {
        command.pre_exec(|| {
            setsid()?;
            Ok(ioctl_tiocsctty(BorrowedFd::borrow_raw(0))?)
        });
    }
    command
}

/// Run `program` in a terminal and press `keys`, of which the last one quits.
/// Returns what it wrote to the terminal. Ctrl-C (`\x03`) quits the board from
/// anywhere; a `q` that ends up in an input would leave the test waiting forever.
pub fn run_in_terminal(program: Command, keys: &str) -> String {
    let (status, output) = try_in_terminal(program, keys);
    assert!(status.success(), "{status}: {output}");
    output
}

/// Like [`run_in_terminal`], for a program that may fail.
pub fn try_in_terminal(program: Command, keys: &str) -> (ExitStatus, String) {
    let (mut pty, terminal) = open_terminal();
    let mut program = in_terminal(program, &terminal);
    let mut running = program.spawn().expect("run the program");
    // Both keep the terminal open.
    drop((program, terminal));

    // The board writes nothing before it is ready for keys, and can only exit once
    // everything it wrote is read. On Linux the end of that is an error.
    let mut output = vec![0];
    pty.read_exact(&mut output).expect("the program starts");
    pty.write_all(keys.as_bytes()).expect("press the keys");
    let _ = pty.read_to_end(&mut output);
    let status = running.wait().expect("wait for the program");
    (status, String::from_utf8_lossy(&output).into_owned())
}

#[test]
fn the_short_times_of_tests_are_what_they_say() {
    assert_eq!(
        COPY_INTERVAL,
        Duration::from_millis(COPY_INTERVAL_MS.parse().unwrap())
    );
}

#[test]
fn programs_find_the_real_git_after_what_a_test_brings_along() {
    let found = |path: &str| {
        let mut shell = with_git("sh");
        let output = shell
            .args(["-c", "command -v git"])
            .env("PATH", path)
            .output();
        String::from_utf8(output.expect("run sh").stdout).expect("utf-8")
    };
    let path = path_with_git("/usr/bin:/bin");
    if cfg!(target_os = "macos") {
        assert!(path.ends_with(":/usr/bin:/bin"), "{path}");
        assert_ne!(found(&path), "/usr/bin/git\n");
    } else {
        assert_eq!(path, "/usr/bin:/bin");
    }

    let temp = tempfile::tempdir().expect("tempdir");
    let bin = temp.path().display();
    write_script(temp.path().join("git"), "#!/bin/sh\n");
    assert_eq!(found(&format!("{bin}:{path}")), format!("{bin}/git\n"));
}

/// Some tests ask for these lists hundreds of times, with many workspaces. When the fake herdr
/// started programs for each of them, that took most of the processor time of those tests.
#[test]
fn the_fake_herdr_lists_what_is_open_without_other_programs() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (herdr, log) = fake_herdr(temp.path());
    track_workspaces(&log);
    for label in ["one", "two"] {
        open_workspace(&herdr, &log, temp.path(), label);
    }

    // Perl is for the lock, once in each call.
    let mut shell = with_git("sh");
    let perl = shell.args(["-c", "command -v perl"]).output();
    let perl = String::from_utf8(perl.expect("run sh").stdout).expect("utf-8");
    let only_perl = temp.path().join("bin");
    fs::create_dir(&only_perl).expect("mkdir");
    symlink(perl.trim(), only_perl.join("perl")).expect("link perl");

    for kind in ["workspace", "tab", "pane"] {
        let list = [kind, "list"];
        let mut command = command_by_hand(&herdr, &log, &list);
        let output = command.env("PATH", &only_perl).output();
        let output = output.expect("run fake herdr");
        assert!(output.stderr.is_empty(), "{output:?}");
        let answer: Value = serde_json::from_slice(&output.stdout).expect("json");
        assert_eq!(answer["result"], by_hand(&herdr, &log, &list));
        let listed = answer["result"][format!("{kind}s")].as_array();
        assert_eq!(listed.expect("a list").len(), 2, "{answer}");
    }
}

/// A fake Herdr that keeps workspaces: w1:t1 has w1:p1 and w1:p9, with the focus on w1:p1;
/// w1:t2 has w1:p2; w2:t1 has w2:p1.
fn herdr_with_tabs_and_workspaces(temp: &Path) -> (PathBuf, PathBuf) {
    let (herdr, log) = fake_herdr(temp);
    track_workspaces(&log);
    let directory = temp.to_str().expect("UTF-8");
    open_workspace(&herdr, &log, temp, "one");
    by_hand(
        &herdr,
        &log,
        &[
            "tab",
            "create",
            "--workspace",
            "w1",
            "--cwd",
            directory,
            "--label",
            "two",
        ],
    );
    open_workspace(&herdr, &log, temp, "other");
    add_pane(&log, "w1:p9", "w1:t1", "");
    let state = PathBuf::from(format!("{}.state", log.display()));
    fs::write(state.join("tabs/w1:t1/focused"), "w1:p1").expect("focus on the first pane");
    (herdr, log)
}

#[test]
fn the_fake_herdr_moves_a_pane_to_an_existing_tab() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (herdr, log) = herdr_with_tabs_and_workspaces(temp.path());

    let result = by_hand(&herdr, &log, &["pane", "move", "w1:p1", "--tab", "w1:t2"]);
    let moved = &result["move_result"];
    assert_eq!(moved["pane"]["pane_id"], "w1:p1");
    assert_eq!(moved["pane"]["tab_id"], "w1:t2");
    assert_eq!(moved["pane"]["workspace_id"], "w1");
    let source = &moved["source_layout"];
    assert_eq!(source["tab_id"], "w1:t1");
    assert_eq!(source["workspace_id"], "w1");
    assert_eq!(source["focused_pane_id"], "w1:p9");
    assert_eq!(source["panes"], serde_json::json!([{"pane_id": "w1:p9"}]));
}

#[test]
fn the_fake_herdr_moves_a_pane_to_a_new_tab_and_closes_its_empty_source_tab() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (herdr, log) = herdr_with_tabs_and_workspaces(temp.path());

    let result = by_hand(
        &herdr,
        &log,
        &[
            "pane",
            "move",
            "w1:p2",
            "--new-tab",
            "--workspace",
            "w1",
            "--label",
            "Scrum",
            "--no-focus",
        ],
    );
    let moved = &result["move_result"];
    assert_eq!(moved["pane"]["pane_id"], "w1:p2");
    assert_eq!(moved["pane"]["tab_id"], "w1:t3");
    assert_eq!(moved["pane"]["workspace_id"], "w1");
    assert!(moved["source_layout"].is_null(), "{result}");
    let listed = by_hand(&herdr, &log, &["tab", "list", "--workspace", "w1"]);
    let tabs: Vec<_> = listed["tabs"]
        .as_array()
        .expect("tabs")
        .iter()
        .map(|tab| tab["tab_id"].as_str().expect("an id").to_string())
        .collect();
    assert_eq!(tabs, ["w1:t1", "w1:t3"]);

    // Neither does another tab made afterwards take an id that is there already.
    let directory = temp.path().to_str().expect("UTF-8");
    let created = by_hand(
        &herdr,
        &log,
        &[
            "tab",
            "create",
            "--workspace",
            "w1",
            "--cwd",
            directory,
            "--label",
            "next",
        ],
    );
    assert_eq!(created["tab"]["tab_id"], "w1:t4");
    assert_eq!(created["root_pane"]["pane_id"], "w1:p3");
}

#[test]
fn the_fake_herdr_moves_a_pane_to_another_workspace_with_a_new_id() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (herdr, log) = herdr_with_tabs_and_workspaces(temp.path());

    let result = by_hand(&herdr, &log, &["pane", "move", "w1:p2", "--tab", "w2:t1"]);
    let moved = &result["move_result"];
    assert_eq!(moved["pane"]["pane_id"], "w2:p2");
    assert_eq!(moved["pane"]["tab_id"], "w2:t1");
    assert_eq!(moved["pane"]["workspace_id"], "w2");
    assert!(moved["source_layout"].is_null(), "{result}");
    // The id that the pane had before still finds it.
    let pane = by_hand(&herdr, &log, &["pane", "get", "w1:p2"]);
    assert_eq!(pane["pane"]["pane_id"], "w2:p2");
    assert_eq!(pane["pane"]["tab_id"], "w2:t1");
    // A tab of that workspace made afterwards gets a pane id of its own.
    let directory = temp.path().to_str().expect("UTF-8");
    let created = by_hand(
        &herdr,
        &log,
        &[
            "tab",
            "create",
            "--workspace",
            "w2",
            "--cwd",
            directory,
            "--label",
            "next",
        ],
    );
    assert_eq!(created["tab"]["tab_id"], "w2:t2");
    assert_eq!(created["root_pane"]["pane_id"], "w2:p3");
}

#[test]
fn the_fake_herdr_moves_a_pane_to_a_new_workspace() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (herdr, log) = herdr_with_tabs_and_workspaces(temp.path());

    let result = by_hand(
        &herdr,
        &log,
        &["pane", "move", "w1:p1", "--new-workspace", "--no-focus"],
    );
    let moved = &result["move_result"];
    assert_eq!(moved["pane"]["pane_id"], "w3:p2");
    assert_eq!(moved["pane"]["tab_id"], "w3:t1");
    assert_eq!(moved["pane"]["workspace_id"], "w3");
    let source = &moved["source_layout"];
    assert_eq!(source["tab_id"], "w1:t1");
    assert_eq!(source["workspace_id"], "w1");
    assert_eq!(source["focused_pane_id"], "w1:p9");
    assert_eq!(source["panes"], serde_json::json!([{"pane_id": "w1:p9"}]));

    // A tab of the new workspace made afterwards takes neither its number nor its pane's.
    let directory = temp.path().to_str().expect("UTF-8");
    let created = by_hand(
        &herdr,
        &log,
        &[
            "tab",
            "create",
            "--workspace",
            "w3",
            "--cwd",
            directory,
            "--label",
            "next",
        ],
    );
    assert_eq!(created["tab"]["tab_id"], "w3:t2");
    assert_eq!(created["root_pane"]["pane_id"], "w3:p3");
}

#[test]
fn the_fake_herdr_numbers_new_tabs_of_moved_panes_without_repeats() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (herdr, log) = fake_herdr(temp.path());
    let directory = temp.path().to_str().expect("UTF-8");
    add_pane(&log, "w1:p1", "w1:t1", "");
    add_pane(&log, "w1:p2", "w1:t1", "");

    let moved = by_hand(
        &herdr,
        &log,
        &[
            "pane",
            "move",
            "w1:p1",
            "--new-tab",
            "--workspace",
            "w1",
            "--no-focus",
        ],
    );
    let moved_to = moved["move_result"]["pane"]["tab_id"]
        .as_str()
        .expect("a tab");
    assert_eq!(moved_to, "w1:t2");
    let created = by_hand(
        &herdr,
        &log,
        &[
            "tab",
            "create",
            "--workspace",
            "w1",
            "--cwd",
            directory,
            "--label",
            "next",
        ],
    );
    let created_tab = created["tab"]["tab_id"].as_str().expect("a tab");
    assert_ne!(created_tab, moved_to);
    assert_eq!(created_tab, "w1:t3");

    // And a second pane that moves into a tab of its own does not take that one either.
    let moved = by_hand(
        &herdr,
        &log,
        &[
            "pane",
            "move",
            "w1:p2",
            "--new-tab",
            "--workspace",
            "w1",
            "--no-focus",
        ],
    );
    let moved_to = moved["move_result"]["pane"]["tab_id"]
        .as_str()
        .expect("a tab");
    assert_ne!(moved_to, created_tab);
    assert_eq!(moved_to, "w1:t4");
}

#[test]
fn the_fake_herdr_lists_a_tab_numbered_a_thousand() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (herdr, log) = fake_herdr(temp.path());
    track_workspaces(&log);
    let state = PathBuf::from(format!("{}.state", log.display()));
    let tabs = state.join("workspaces/1/tabs");
    fs::create_dir_all(&tabs).expect("tabs");
    for (number, label) in [
        ("1", "one"),
        ("2", "two"),
        ("10", "ten"),
        ("100", "hundred"),
        ("999", "last"),
    ] {
        fs::write(tabs.join(number), format!("{label}\n\n\n\n")).expect("a tab");
    }
    fs::write(state.join("workspaces/1/next_tab"), "999\n").expect("the next tab");
    let directory = temp.path().to_str().expect("UTF-8");

    let created = by_hand(
        &herdr,
        &log,
        &[
            "tab",
            "create",
            "--workspace",
            "w1",
            "--cwd",
            directory,
            "--label",
            "thousand",
        ],
    );
    assert_eq!(created["tab"]["tab_id"], "w1:t1000");
    let listed = by_hand(&herdr, &log, &["tab", "list"]);
    let ids: Vec<_> = listed["tabs"]
        .as_array()
        .expect("tabs")
        .iter()
        .map(|tab| tab["tab_id"].as_str().expect("an id").to_string())
        .collect();
    assert_eq!(
        ids,
        ["w1:t1", "w1:t2", "w1:t10", "w1:t100", "w1:t999", "w1:t1000"]
    );

    // More digits than the fake Herdr knows are an error, not left out.
    fs::write(tabs.join("10000"), "too many\n\n\n\n").expect("a tab");
    let output = command_by_hand(&herdr, &log, &["tab", "list"])
        .output()
        .expect("run fake herdr");
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("number_too_long") && stderr.contains("10000"),
        "{stderr}"
    );
}

#[test]
fn the_fake_herdr_numbers_workspaces_past_a_thousand_without_repeats() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (herdr, log) = fake_herdr(temp.path());
    track_workspaces(&log);
    let state = PathBuf::from(format!("{}.state", log.display()));
    let open = state.join("workspaces");
    // Up to 999 workspaces are there already; the next two are the thousandth and the one after.
    for number in 1..=999 {
        let workspace = open.join(number.to_string());
        fs::create_dir_all(workspace.join("tabs")).expect("a workspace");
        fs::write(workspace.join("label"), format!("w{number}\n")).expect("its label");
        fs::write(workspace.join("tabs/1"), "\n\n\n\n").expect("its tab");
    }
    let directory = temp.path().to_str().expect("UTF-8");
    let create = |label: &str| {
        by_hand(
            &herdr,
            &log,
            &["workspace", "create", "--cwd", directory, "--label", label],
        )
    };

    assert_eq!(create("thousandth")["workspace"]["workspace_id"], "w1000");
    assert_eq!(create("next")["workspace"]["workspace_id"], "w1001");
    let listed = by_hand(&herdr, &log, &["workspace", "list"]);
    let workspaces = listed["workspaces"].as_array().expect("workspaces");
    assert_eq!(workspaces.len(), 1001);
    let tail: Vec<_> = workspaces[999..]
        .iter()
        .map(|workspace| workspace["workspace_id"].as_str().expect("an id"))
        .collect();
    assert_eq!(tail, ["w1000", "w1001"]);
    assert_eq!(workspaces[999]["label"], "thousandth");
    assert_eq!(workspaces[1000]["label"], "next");
}

/// A shell that runs a command in the background ignores `INT` and `QUIT`, and `nohup` also
/// `HUP`. Tests give their children the default handlers back.
#[test]
fn the_processes_of_tests_start_with_the_default_signal_handlers() {
    use std::os::unix::process::ExitStatusExt;

    /// Set in the process that ignores the signals and runs this test again.
    const IGNORED: &str = "HERDR_SCRUM_TEST_SIGNALS_IGNORED";
    if env::var_os(IGNORED).is_none() {
        // This process has the default handlers, so there would be nothing to restore. Run
        // the test again in a process that ignores them, as one in the background has them.
        let own = env::current_exe().expect("the test program");
        let (_, module) = module_path!().split_once("::").expect("a module");
        let mut command = start("sh");
        command.args(["-c", r#"trap '' INT HUP TERM QUIT; exec "$0" --exact "$1""#]);
        command
            .arg(own)
            .arg(format!(
                "{module}::the_processes_of_tests_start_with_the_default_signal_handlers"
            ))
            .env(IGNORED, "1");
        let output = command.output().expect("run the test again");
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(
            output.status.success() && text.contains("1 passed"),
            "the test failed in a process that ignores the signals:\n{text}",
        );
        return;
    }

    for signal in [libc::SIGINT, libc::SIGHUP, libc::SIGTERM, libc::SIGQUIT] {
        // SAFETY: a query with a null action only writes the current one into `action`.
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        let asked = unsafe { libc::sigaction(signal, std::ptr::null(), &mut action) };
        assert_eq!(asked, 0, "{signal}");
        assert_eq!(action.sa_sigaction, libc::SIG_IGN, "{signal} is ignored");

        // `exec`, because a non-interactive shell of some systems ignores SIGQUIT itself.
        let mut command = start("sh");
        command.args(["-c", &format!("exec /bin/kill -{signal} $$")]);
        let status = command.status().expect("run sh");
        assert_eq!(status.signal(), Some(signal), "{signal}");
    }
}

/// The fake Herdr ends its waits when the process of the test is gone.
#[test]
fn the_processes_of_tests_know_the_process_of_the_test() {
    let output = start("sh")
        .args(["-c", r#"printf '%s' "$HERDR_SCRUM_TEST_PID""#])
        .output()
        .expect("run sh");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).expect("utf-8"),
        process::id().to_string()
    );
}
