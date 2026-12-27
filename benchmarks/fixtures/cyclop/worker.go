package rates

type Worker struct {
	jobs <-chan int
}

func (w Worker) Try() int {
	adjust := func(n int) int {
		if n == 0 {
			return 1
		}
		return n
	}
	select {
	case n, ok := <-w.jobs:
		if !ok {
			return -1
		}
		return adjust(n)
	default:
		return 0
	}
}
