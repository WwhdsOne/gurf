package ssacross

import (
	base "example.org/ssacross/number-pair"
	r "example.org/ssacross/relay"
)

func forwarded(x int) (int, int) { return r.Pair(x) }

func Report(x int) int {
	base.Pair(x, 7)
	r.Pair(x)
	forwarded(x)
	r.Record(x)
	_, value := forwarded(x)
	return value
}

func Local(r struct{ Pair func(int) }) { r.Pair(1) }
