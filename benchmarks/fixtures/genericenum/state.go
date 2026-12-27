package dispatch

import "example.org/dispatch/remote"

type Power byte

const (
	Off Power = iota
	Ready
	Busy
	Running = Busy
)

type Speed uint8

const (
	Still Speed = 0
	Slow  Speed = 2
	Fast  Speed = 4
)

type State = Power
type Link = remote.Link

type Device interface {
	~uint8
	State | Speed
}

type Reading interface {
	Device | remote.Channel
}

type Labels[K Device] map[K]string
type Index[K Device] = Labels[K]
type Cell[V Device] struct {
	Value V
}

func echo[V Device](v V) V { return v }
