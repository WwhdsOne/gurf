package remote

type Link uint8

const (
	Down Link = iota
	Up
	reserved
	Throttled
)

type Channel interface{ Link }
