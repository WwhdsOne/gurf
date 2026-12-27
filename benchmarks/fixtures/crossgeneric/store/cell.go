package store

type Cell[T any] struct {
	Value T
}

func (c Cell[V]) Read() V { return c.Value }

func New[T any](value T) Cell[T] {
	return Cell[T]{Value: value}
}

type Reader[T any] interface {
	Read() T
}

type Pair[K, V any] struct {
	Key   K
	Value V
}

func (p *Pair[A, B]) Both() (A, B) { return p.Key, p.Value }

func Fetch[T any](c Cell[T]) T { return c.Value }

func First[T any](values []T) T { return values[0] }
