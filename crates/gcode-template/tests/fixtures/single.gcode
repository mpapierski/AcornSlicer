; Synthetic single-nozzle macro. Text expansion test only.
M140 S[bed_temperature_initial_layer_single]
{if (filament_type[0] == "PLA") and !spiral_mode}; standard cooling
{elsif filament_type[0] =~ /PETG.*/}; reduced cooling
{else}; default cooling
{endif}; next layer {layer_num + 1}
; limit {min(max_layer_z + 5.0, 245.0)}
; indexed [nozzle_temperature[current_extruder]]
; label {zdigits(layer_num, 4)}
