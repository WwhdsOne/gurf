package extremeexpr

type Count int

// The quotient keeps the 512-bit floating representation of its operands.
const peak = 0x1p2000000
const unit = peak / peak
const tiny = 1e-1000000000

const (
	Zero     Count = 0
	One      Count = 1
	Negative Count = -1
	Upper          = Count(unit + 15*0x1p-511)
	Lower          = Count(unit - 15*0x1p-512)
	Opposite       = Count(-unit + 0x1p-512)
	Residual       = Count((unit-0x1p-512)<<500 - (1 << 500))
	Exact          = Count((tiny + 0x1p500 + 0x1p-100 - 0x1p500) * 0x1p100)
)

func Complete(n Count) {
	switch n {
	case Zero, One, Negative:
	}
}

func Partial(n Count) {
	switch n {
	case Zero:
	}
}

var Weights = map[Count]int{One: 1}
