; Heating test program: what a slicer start sequence does with the
; heaters, then a short move sequence and a cool-down. M104/M140/M106/M107
; are queued: they take effect at their point of the print.
; kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim run configs/printers/heat.gcode
M140 S60            ; bed target, no wait
M104 S150           ; hotend preheat, no wait
G28                 ; home while heating
M190 S60            ; wait for the bed
M109 S205           ; hotend to printing temperature, wait
M105
M106 S255           ; part fan full
G90
G1 Z5 F600
G1 X50 Y50 F6000
G1 X150
G1 Y150
G1 X50
G1 Y50
M107
M104 S0             ; heaters off
M140 S0
M400                ; wait for the queue (the targets above are queued)
M105
