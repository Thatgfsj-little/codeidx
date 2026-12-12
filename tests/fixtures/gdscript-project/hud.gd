extends Control

func redraw_meter() -> void:
    self.apply_health(10)

func apply_health(value: int) -> void:
    visible = value > 0
