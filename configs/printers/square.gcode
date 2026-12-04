; Motion-only test program: home, a square, a diagonal, relative moves.
; kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim exec --file configs/printers/square.gcode --stats  (start with M17: console lines do not enable the motors)
G28                 ; home X, Y, Z
G90
G1 Z5 F600
G1 X50 Y50 F6000
G1 X150             ; square
G1 Y150
G1 X50
G1 Y50
G1 X180 Y170 Z10    ; diagonal
G4 P100
G91
G1 X-10 Y-10        ; relative
G1 Z-2
G90
M114
