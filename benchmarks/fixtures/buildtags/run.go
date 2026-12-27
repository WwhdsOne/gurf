package app

import "example.org/tagtest/model"

func Run(v model.State) {
	model.New()
	model.Backup()
	switch v {
	case model.Ready:
	}
}
