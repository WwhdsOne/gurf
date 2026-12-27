package queue

type Queue[T any] struct {
	items <-chan T
}

func (q *Queue[T]) Poll(valid func(T) bool, retry bool) bool {
	accept := func(v T) bool {
		if retry && !valid(v) {
			return valid(v)
		}
		return true
	}
	select {
	case v, ok := <-q.items:
		return ok && accept(v)
	default:
		return false
	}
}

var Score = func(values []int) int {
	total := 0
	for _, v := range values {
		if v > 0 || v < -10 {
			total += v
		}
	}
	return total
}

func Bucket(x any) int {
	switch x.(type) {
	case bool, int:
		return 1
	case string:
		return 2
	default:
		return 0
	}
}

//gocyclo:ignore
func Skip(n int) bool {
	return n == 1 || n == 3 || n == 5 || n == 7
}
