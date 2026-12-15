function logged(target: object, key: string, desc: PropertyDescriptor): PropertyDescriptor {
  return desc;
}

export class Cart {
  items: number[] = [];

  @logged
  total(): number {
    let sum = 0;
    for (const i of this.items) if (i > 0) sum += i;
    return sum;
  }

  count(): number {
    return this.items.length;
  }
}
