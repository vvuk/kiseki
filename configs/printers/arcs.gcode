; Arcs (G2/G3) on one circle of radius 10 around X110 Y110, no extrusion:
; the simulator test `arc_file_follows_the_circle_end_to_end` runs it.
G28
G90
G17
G1 Z5 F600
G1 X100 Y110 F6000
; Half circle clockwise over the top, centre as offsets.
G2 X120 Y110 I10 J0 F1200
; A quarter counter-clockwise, the shorter way, by radius.
G3 X110 Y120 R10
; Three quarters clockwise (negative radius: the longer arc).
G2 X100 Y110 R-10
; A full circle counter-clockwise.
G3 X100 Y110 I10 J0
; A half-turn helix clockwise over the top, up 1 mm.
G2 X120 Y110 Z6 I10 J0
M400
