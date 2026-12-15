#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# USB capture on a printer host (ksk-g0ot, docs/proposals/usb-traffic-proposal.md
# "Measurement"). Runs ON the host (copy it there, or pipe it through ssh:
# `ssh <host> 'bash -s' -- start < scripts/usb-capture.sh`). Needs sudo for
# usbmon and the tracer. Touches no board: it only records.
#
#   usb-capture.sh start [BUS]   start the recorders (default bus 1); prints the run dir
#   usb-capture.sh mark LABEL    mark a phase in usbmon (marks.txt) and in the trace
#   usb-capture.sh stop          stop every recorder, restore the tracer, print counts
#   usb-capture.sh status        what is running
#
# Recorders (all under $RUN, a dir in ~/kiseki/): usbmon text API of the bus
# (usbmon.txt), the kernel log (dmesg.txt), the function tracer on the dwc2
# channel interrupts and the hub's TT and reset paths (ftrace.txt; skipped,
# with ftrace-skipped.txt saying so, unless the kernel has at least one
# dwc2_* function: another host controller has only the usb-core ones),
# /proc/interrupts and the dwc2 debugfs `state` once a second (irq.txt,
# dwc2-state.txt, the last 120 s kept), usbmon's own counters (usbmon-stats-*.txt).
# Analyse with scripts/usbmon-summary.py (see its --help).
set -euo pipefail
cmd=${1:-status}
STATE=~/kiseki/usb-capture.current
T=/sys/kernel/debug/tracing
DWC2=$(ls -d /sys/kernel/debug/usb/*.usb 2>/dev/null | while read -r d; do
    sudo -n test -e "$d/hw_params" && echo "$d"; done | head -1 || true)

case "$cmd" in
start)
    [ -e "$STATE" ] && { echo "already running: $(cat "$STATE") (stop first)"; exit 1; }
    BUS=${2:-1}
    RUN=~/kiseki/usbcap-$(date +%Y%m%d-%H%M%S)
    mkdir -p "$RUN"
    echo "$RUN" > "$STATE"
    echo "$BUS" > "$RUN/bus"
    sudo -n modprobe usbmon
    { uname -a; date --iso-8601=ns; lsusb -t; for d in /sys/bus/usb/devices/"$BUS"-*; do
        [ -e "$d/devnum" ] && echo "$(basename "$d") devnum=$(cat "$d/devnum") $(cat "$d/product" 2>/dev/null)"; done
    } > "$RUN/devices.txt" 2>&1
    sudo -n cat "/sys/kernel/debug/usb/usbmon/${BUS}s" > "$RUN/usbmon-stats-start.txt" 2>&1 || true
    # usbmon: text API, 32 data bytes per event. To RAM first (fast reader:
    # the text API drops events when its reader falls behind, counted in 1s).
    setsid nohup sudo -n sh -c "exec cat /sys/kernel/debug/usb/usbmon/${BUS}u" \
        > "$RUN/usbmon.txt" 2>/dev/null < /dev/null & echo $! > "$RUN/pid.usbmon"
    setsid nohup dmesg -w -T > "$RUN/dmesg.txt" 2>&1 < /dev/null & echo $! > "$RUN/pid.dmesg"
    # Function tracer: dwc2 channel interrupt kinds, the hub's TT clear and resets.
    # Only the wanted functions that this kernel has (a host without dwc2, like
    # the Sovol's EHCI/OHCI, has none of the dwc2 ones). The filter is set while
    # the tracer is still `nop`, and the function tracer is never enabled with
    # an empty filter: that would trace every function and load the host.
    WANT="dwc2_hc_xacterr_intr dwc2_hc_nak_intr dwc2_hc_nyet_intr dwc2_hc_ack_intr dwc2_hc_frmovrun_intr dwc2_hc_babble_intr dwc2_hc_ahberr_intr dwc2_hc_stall_intr usb_hub_clear_tt_buffer hub_tt_work hub_port_reset usb_reset_device"
    HAVE=$(sudo -n cat $T/available_filter_functions 2>/dev/null | awk '{print $1}' | grep -xF -f <(printf '%s\n' $WANT) | tr '\n' ' ' || true)
    case " $HAVE" in *" dwc2_"*) HAVE_DWC2=1 ;; *) HAVE_DWC2= ;; esac
    if [ -z "$HAVE_DWC2" ]; then
        echo "function tracer SKIPPED: no dwc2_* filter function exists in available_filter_functions (or tracefs is unreadable); usbmon, dmesg and the irq sampler still run" | tee "$RUN/ftrace-skipped.txt"
        : > "$RUN/ftrace.txt"
    else
        sudo -n cat $T/buffer_size_kb > "$RUN/ftrace-buffer-orig"
        if sudo -n sh -c "
            set -e
            echo 0 > $T/tracing_on
            echo nop > $T/current_tracer
            echo > $T/trace
            echo 16384 > $T/buffer_size_kb
            echo '$HAVE' > $T/set_ftrace_filter
            echo function > $T/current_tracer
            echo 1 > $T/tracing_on"; then
            echo "$HAVE" > "$RUN/ftrace-used"
            setsid nohup sudo -n sh -c "exec cat $T/trace_pipe" > "$RUN/ftrace.txt" 2>/dev/null < /dev/null &
            echo $! > "$RUN/pid.ftrace"
        else
            echo "function tracer FAILED to start; turning it off" | tee "$RUN/ftrace-skipped.txt"
            sudo -n sh -c "echo 0 > $T/tracing_on; echo nop > $T/current_tracer; echo > $T/set_ftrace_filter" || true
            : > "$RUN/ftrace.txt"
        fi
    fi
    # Once a second: interrupt counts and the dwc2 host channel state (last 120 s).
    setsid nohup bash -c "
        while :; do
            echo \"== \$(date +%s.%N)\"; grep -iE 'dwc|usb' /proc/interrupts
            if [ -n '$DWC2' ]; then
                { echo \"== \$(date +%s.%N)\"; sudo -n cat '$DWC2/state'; } >> '$RUN/dwc2-state.txt'
                [ \$(wc -l < '$RUN/dwc2-state.txt') -gt 40000 ] && tail -n 20000 '$RUN/dwc2-state.txt' > '$RUN/dwc2-state.tmp' && mv '$RUN/dwc2-state.tmp' '$RUN/dwc2-state.txt'
            fi
            sleep 1
        done" > "$RUN/irq.txt" 2>&1 < /dev/null & echo $! > "$RUN/pid.sampler"
    sleep 1
    echo "$RUN"
    ;;
mark)
    RUN=$(cat "$STATE")
    shift
    label="$*"
    ts=$(tail -n 1 "$RUN/usbmon.txt" | awk '{print $2}')
    echo "${ts:-0} $label" >> "$RUN/marks.txt"
    [ -e "$RUN/ftrace-used" ] && { echo "PHASE $label" | sudo -n tee $T/trace_marker > /dev/null; }
    echo "$(date --iso-8601=ns) $label" >> "$RUN/marks-wall.txt"
    echo "marked '$label' at usbmon ts ${ts:-none}"
    ;;
stop)
    [ -e "$STATE" ] || { echo "nothing running"; exit 0; }
    RUN=$(cat "$STATE")
    BUS=$(cat "$RUN/bus")
    for p in sampler dmesg; do
        [ -e "$RUN/pid.$p" ] && kill "$(cat "$RUN/pid.$p")" 2>/dev/null || true
    done
    # The sudo'd readers: stop them by their command line.
    # (The [c] keeps the pattern from matching the pkill's own sudo parent.)
    sudo -n pkill -f "[c]at /sys/kernel/debug/usb/usbmon/${BUS}u" || true
    sudo -n pkill -f "[c]at $T/trace_pipe" || true
    # Restore the tracer when this run started one, or when one is on anyway
    # (a run of the older script left no marker).
    cur=$(sudo -n cat $T/current_tracer 2>/dev/null || true)
    if [ -e "$RUN/ftrace-used" ] || { [ -n "$cur" ] && [ "$cur" != nop ]; }; then
        orig=$(cat "$RUN/ftrace-buffer-orig" 2>/dev/null | grep -oE '[0-9]+' | tail -n 1 || true)
        orig=${orig:-1408}
        sudo -n sh -c "echo 0 > $T/tracing_on; echo nop > $T/current_tracer; echo > $T/set_ftrace_filter; echo $orig > $T/buffer_size_kb" || true
    else
        echo "no function tracer was started in this run; tracefs left alone"
    fi
    sudo -n cat "/sys/kernel/debug/usb/usbmon/${BUS}s" > "$RUN/usbmon-stats-stop.txt" 2>&1 || true
    rm -f "$STATE"
    sleep 0.5
    echo "$RUN: $(wc -l < "$RUN/usbmon.txt") usbmon events, $(wc -l < "$RUN/ftrace.txt" 2>/dev/null || echo 0) trace lines"
    echo "usbmon counters at stop:"; cat "$RUN/usbmon-stats-stop.txt"
    echo "left running (should be empty):"
    pgrep -af "[u]sbmon/${BUS}u|[t]race_pipe|[d]mesg -w" || true
    echo "(usbmon stays loaded; 'sudo modprobe -r usbmon' to unload)"
    ;;
status)
    [ -e "$STATE" ] && echo "running: $(cat "$STATE")" || echo "nothing running"
    pgrep -af "[u]sbmon/|[t]race_pipe|[d]mesg -w" || true
    ;;
*)
    echo "usage: $0 start [BUS] | mark LABEL | stop | status"; exit 2 ;;
esac
