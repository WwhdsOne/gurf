package flow

func Apply[A, B any](in A, fn func(A) B) B { return fn(in) }

func Try[A, B any](in A, fn func(A) (B, error)) (B, error) { return fn(in) }

func Bind[A, B any](in A, fn func(A) B) func() B {
	return func() B { return fn(in) }
}

type Task[T any] func() T

func Freeze[A, B any](in A, fn func(A) B) Task[B] {
	return func() B { return fn(in) }
}

type Stage[A, B any] struct {
	Run func(A) B
}

func Head[K comparable, V any](table map[K][]V, key K) V { return table[key][0] }

func Echo[T any](value T) T { return value }

func (s Stage[A, B]) Execute(value A) B { return s.Run(value) }
