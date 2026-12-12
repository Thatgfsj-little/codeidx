class_name Player extends Node

signal health_changed(value: int)
@export var max_health: int = 100
@onready var label: Label = $Label
const ICON_PATH := "res://ui/player.svg"
enum State { IDLE, MOVING = 3 }
enum { LEFT = -1, RIGHT = 1 }

class Counter:
    var value := 0
    func reset() -> void:
        value = 0
    func start() -> void:
        self.reset()

func _init() -> void:
    reset()

func _ready() -> void:
    var local := 10
    const BONUS := 2
    self.apply_health(local + BONUS)

func reset() -> void:
    apply_health(max_health)

func apply_health(value: int) -> void:
    health_changed.emit(value)

func dynamic(other) -> void:
    other.apply_health(0)
    $Child.apply_health(1)
    self.label.apply_health(2)
    call("apply_health", 3)
