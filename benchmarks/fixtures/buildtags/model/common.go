package model

type Result[T any] struct{}
type Fallback struct{}
type State int

const Ready State = 0

func New() Result[int] { return Result[int]{} }
func Backup() Fallback { return Fallback{} }
