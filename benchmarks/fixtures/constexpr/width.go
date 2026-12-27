package levels

type Bits uint

const (
	AllBits      = ^Bits(0)
	LowBits Bits = 0xffffffff
	NoBits  Bits = 0
)

func Width(x Bits) {
	switch x {
	case AllBits:
	}
}

type Rank int

const (
	First  Rank = 1
	Second Rank = 2
	Third       = (Rank)(3)
)

func Position(v Rank) {
	switch v {
	case First, Second:
	}
}
