Chart.prototype.destroy = function(easingDecimal) {
  this.clear();
  Chart.pluginService.notifyPlugins('destory', [this]);
  delete Chart.instances[this.id];
};
