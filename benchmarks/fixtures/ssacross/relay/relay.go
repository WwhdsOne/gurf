package relay

import "example.org/ssacross/number-pair"

func Pair(x int) (int, int) {
	original, next := numbers.Pair(x, 3)
	return next, original
}

func Record(x int) int { return numbers.Add(x) }
