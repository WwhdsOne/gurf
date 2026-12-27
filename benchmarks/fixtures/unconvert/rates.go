package rates

import "time"

type Cents int64
type Count = int

type Item struct {
	Price Cents
}

func Stock() []Item {
	return []Item{{Price: 25}}
}

func Price(n int64) Cents {
	return Cents(n)
}

func Delay() time.Duration {
	return time.Duration(time.Minute * 3)
}

func Box(n int) any {
	return int(n)
}

func Tax(rate float64) float64 {
	return float64(rate * 1.05)
}
