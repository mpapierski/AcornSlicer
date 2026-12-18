; Synthetic dual-nozzle macro. Text expansion test only.
; active nozzle [initial_nozzle_id], bed [curr_bed_type]
{if curr_bed_type == "Textured PEI Plate"}; textured
{if nozzle_diameter_at_nozzle_id[initial_nozzle_id] == 0.2}; small
{else}; standard
{endif}{elsif curr_bed_type == "Smooth"}; smooth
{else}; other
{endif}M104 T{filament_map[initial_filament_id] % 2} S{nozzle_temperature_initial_layer[initial_filament_id]}
{if wipe_tower_center_pos_valid}; tower [tower_x],[tower_y]
{else}; tower disabled
{endif}; feed {max(200, round(flush_speed[initial_filament_id] / 2.4053 * 60))}
; end Z{max_layer_z + 0.4}
