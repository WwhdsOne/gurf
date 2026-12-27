package pipeline

type Pipeline[T any] struct {
	valid func(T) bool
}

func (p *Pipeline[T]) Pick(groups [][]T, strict bool) bool {
outer:
	for _, group := range groups {
		for _, item := range group {
			if !p.valid(item) && strict {
				continue outer
			}
			return true
		}
	}
	return false
}

func Retry(n int, ready func() bool) bool {
	if ready() {
		return true
	} else if n < 1 {
		return false
	} else {
		if n > 3 {
			n = 3
		}
	}
	return Retry(n-1, ready)
}

func Match(a, b, c, d bool) bool {
	if a && b || c && d {
		return true
	}
	return false
}

//gocognit:ignore
func Skip(xs []int) {
	for _, n := range xs {
		if n < 0 {
			if n < -10 {
				return
			}
		}
	}
}
