package deepsignature

// Extract the leaf of a nested callback type by inference.
func Result[T any](_ func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(T))))))))))))))))))))))) T {
	var zero T
	return zero
}

func Inspect(failed func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(error)))))))))))))))))))))), counted func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(func(uint))))))))))))))))))))))) uint {
	Result(failed)
	Result(counted)
	return uint(Result(counted))
}

// A named result tuple requires its own scope at each level.
type Save func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next error))))))))))))))))))))))))
type Count func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next func() (next uint))))))))))))))))))))))))

func Finalize(save Save, count Count) uint {
	save()()()()()()()()()()()()()()()()()()()()()()()()
	count()()()()()()()()()()()()()()()()()()()()()()()()
	return uint(count()()()()()()()()()()()()()()()()()()()()()()()())
}
