package flow

type Record[T any] struct {
	Value T
	Steps []string
}

func Mark[T any](r Record[T], step string) Record[T] {
	r.Steps = append(r.Steps, step)
	return r
}

func (r Record[T]) Result() T { return r.Value }

func Choose[A, B, C any](first A, second B, third C) B { return second }

func Relay[T any](v T) T { return v }
