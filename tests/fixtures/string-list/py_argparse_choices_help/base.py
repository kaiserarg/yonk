import argparse


def parser():
    p = argparse.ArgumentParser()
    p.add_argument("--format", help="Output format: csv, json, text, yaml")
    return p
