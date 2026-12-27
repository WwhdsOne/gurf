package dispatch

import wire "example.org/dispatch/remote"

func Read[K Reading](k K) {
	switch k {
	case K(Off), K(wire.Up):
	}

	_ = map[K]int{K(Ready): 1}
}

func Mode[K interface{ Speed | State }](value K) {
	switch value {
	case K(Fast), K(Power(Off)):
	}

	_ = Labels[K]{K(Ready): "waiting"}
}

func (c Cell[T]) Show() {
	switch c.Value {
	case T(Ready):
	}
}

func Check(c Cell[State], s Speed) {
	switch c.Value {
	case Off:
	}
	switch echo[Speed](s) {
	case Slow:
	}
	copy := echo(s)
	switch copy {
	case Fast:
	}
	_ = Index[State]{Busy: "running"}
}

func Remote(stage Link) {
	switch stage {
	case wire.Down:
	}
}

func Mixed[T State | string](value T) {
	switch value {
	}
}

func Numeric[T ~uint8](value T) {
	switch value {
	case T(Off):
	}
}

type Unclassified byte

func Open[T Speed | Unclassified](value T) {
	switch value {
	case T(Still):
	}
}

func Complete[T Device](value T) {
	switch value {
	case T(Off), T(Ready), T(Busy), T(Fast):
	}
}
